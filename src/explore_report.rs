//! Read-only graph reports for Explore and its finite JSON mode.

use std::path::Path;

use serde::Serialize;

use crate::errors::{Result, TokenSaveError};
use crate::tokensave::{sync_in_progress, TokenSave};
use crate::types::{Edge, Node, TraversalDirection, TraversalOptions};

mod constants {
    pub(super) const MATCH_LIMIT: usize = 50;
    pub(super) const GRAPH_LIMIT: usize = 50;
    #[cfg(feature = "tui")]
    pub(super) const DEAD_CODE_LIMIT: usize = 50;
    pub(super) const AMBIGUITY_LIMIT: usize = 10;
    pub(super) const IMPACT_DEPTH: u32 = 2;
    pub(super) const PREVIEW_LINES: usize = 12;
    pub(super) const PREVIEW_LINE_CHARS: usize = 200;
    pub(super) const PREVIEW_BYTES: u64 = 1024 * 1024;
    pub(super) const LAST_SYNC_AT: &str = "last_sync_at";
}

use constants::{
    AMBIGUITY_LIMIT, GRAPH_LIMIT, IMPACT_DEPTH, MATCH_LIMIT, PREVIEW_BYTES, PREVIEW_LINES,
    PREVIEW_LINE_CHARS,
};

#[derive(Serialize)]
struct IndexContext {
    project: String,
    branch: Option<String>,
    checkout_branch: Option<String>,
    last_index_at: Option<u64>,
    fallback_warning: Option<String>,
    commits_since_index: Option<usize>,
    sync_in_progress: bool,
}

#[derive(Serialize)]
struct Listing<T> {
    rows: Vec<T>,
    limit: usize,
    truncated: bool,
}

impl<T> Listing<T> {
    fn new(rows: impl IntoIterator<Item = T>, limit: usize) -> Self {
        let mut rows: Vec<_> = rows.into_iter().take(limit + 1).collect();
        let truncated = rows.len() > limit;
        rows.truncate(limit);
        Self {
            rows,
            limit,
            truncated,
        }
    }

    #[cfg(feature = "tui")]
    fn present<U>(self, convert: impl FnMut(T) -> U) -> tokensave_tui::ExploreRows<U> {
        tokensave_tui::ExploreRows {
            rows: self.rows.into_iter().map(convert).collect(),
            limit: self.limit,
            truncated: self.truncated,
        }
    }
}

#[derive(Serialize)]
struct Symbol {
    id: String,
    qualified_name: String,
    kind: &'static str,
    file: String,
    line: u32,
}

impl From<Node> for Symbol {
    fn from(node: Node) -> Self {
        Self {
            id: node.id,
            qualified_name: if node.qualified_name.is_empty() {
                node.name
            } else {
                node.qualified_name
            },
            kind: node.kind.as_str(),
            file: node.file_path,
            line: display_line(node.start_line),
        }
    }
}

#[derive(Serialize)]
struct Relationship {
    symbol: Symbol,
    source_id: String,
    target_id: String,
    kind: &'static str,
    line: Option<u32>,
    resolved_by: Option<&'static str>,
    exact: Option<bool>,
}

impl Relationship {
    fn new(node: Node, edge: Edge) -> Self {
        Self {
            symbol: node.into(),
            source_id: edge.source,
            target_id: edge.target,
            kind: edge.kind.as_str(),
            line: edge.line.map(display_line),
            resolved_by: edge.resolved_by.map(crate::types::ResolvedBy::as_str),
            exact: edge.resolved_by.map(crate::types::ResolvedBy::is_exact),
        }
    }
}

#[derive(Serialize)]
struct Ambiguity {
    name: String,
    file: String,
    line: u32,
    candidates: usize,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Preview {
    Available {
        start_line: u32,
        lines: Vec<String>,
        truncated: bool,
    },
    Unavailable {
        reason: String,
    },
}

struct Focus {
    symbol: Symbol,
    signature: Option<String>,
    preview: Preview,
    complexity: Complexity,
    ambiguous_calls: Listing<Ambiguity>,
}

#[derive(Serialize)]
struct TopMatch {
    symbol: Symbol,
    signature: Option<String>,
    preview: Preview,
    complexity: Complexity,
    callers: Listing<Relationship>,
    callees: Listing<Relationship>,
    impact: Listing<Relationship>,
    impact_depth: u32,
    ambiguous_calls: Listing<Ambiguity>,
}

#[derive(Serialize)]
struct Complexity {
    branches: u32,
    loops: u32,
    early_exits: u32,
    max_nesting: u32,
    cognitive: u32,
    unsafe_blocks: u32,
    unchecked_calls: u32,
    assertions: u32,
    distinct_operators: u32,
    distinct_operands: u32,
    total_operators: u32,
    total_operands: u32,
}

#[derive(Serialize)]
struct ExploreReport<'a> {
    index: IndexContext,
    query: &'a str,
    matches: Listing<Symbol>,
    top_match: Option<TopMatch>,
}

/// Open the index and hold one read transaction, so that every part of a
/// report describes the same index even when a sync commits meanwhile.
async fn open_snapshot(root: &Path, branch: Option<&str>) -> Result<TokenSave> {
    let graph = TokenSave::open_read_only(root, branch).await?;
    graph.db().conn().execute("BEGIN", ()).await?;
    Ok(graph)
}

/// Counting commits walks the Git history, so only reports that show the count
/// ask for it.
async fn index_context(
    graph: &TokenSave,
    root: &Path,
    count_commits: bool,
) -> Result<IndexContext> {
    let syncing = sync_in_progress(root);
    let indexed_at = graph.last_index_time().await?;
    let synced_at = graph.db().get_metadata(constants::LAST_SYNC_AT).await?;
    let synced_at = synced_at
        .as_deref()
        .map(str::parse::<i64>)
        .transpose()
        .map_err(|error| TokenSaveError::Config {
            message: format!("Invalid last index timestamp: {error}"),
        })?;
    let timestamp = synced_at.map_or(indexed_at, |synced| synced.max(indexed_at));
    let last_index_at = u64::try_from(timestamp)
        .ok()
        .filter(|timestamp| *timestamp > 0);
    let sync_in_progress = syncing || sync_in_progress(root);
    let branch = graph.serving_branch().map(str::to_owned);
    let checkout = crate::branch::current_branch(root);
    let commits_since_index = last_index_at
        .filter(|_| {
            // An index without branch tracking has no serving branch and
            // describes whatever is checked out.
            count_commits
                && !sync_in_progress
                && !graph.is_fallback()
                && checkout.is_some()
                && (branch.is_none() || checkout == branch)
        })
        .map(|_| graph.git_commits_since(timestamp));
    Ok(IndexContext {
        project: root.display().to_string(),
        branch,
        checkout_branch: checkout,
        last_index_at,
        fallback_warning: graph.fallback_warning().map(str::to_owned),
        commits_since_index,
        sync_in_progress,
    })
}

async fn search(graph: &TokenSave, query: &str) -> Result<Vec<Node>> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    Ok(graph
        .search(query, MATCH_LIMIT + 1)
        .await?
        .into_iter()
        .map(|hit| hit.node)
        .collect())
}

fn relationships(rows: Vec<(Node, Edge)>) -> Listing<Relationship> {
    Listing::new(
        rows.into_iter()
            .map(|(node, edge)| Relationship::new(node, edge)),
        GRAPH_LIMIT,
    )
}

async fn callers(graph: &TokenSave, id: &str) -> Result<Listing<Relationship>> {
    Ok(relationships(graph.get_callers(id, 1).await?))
}

async fn callees(graph: &TokenSave, id: &str) -> Result<Listing<Relationship>> {
    Ok(relationships(graph.get_callees(id, 1).await?))
}

async fn impact(graph: &TokenSave, id: &str) -> Result<Listing<Relationship>> {
    // The engine's impact radius uses incoming BFS. Use its bounded form so
    // we can stop after one extra row instead of retaining the entire radius.
    let impact = crate::graph::traversal::GraphTraverser::new(graph.db())
        .traverse_bfs(
            id,
            &TraversalOptions {
                max_depth: IMPACT_DEPTH,
                direction: TraversalDirection::Incoming,
                limit: u32::try_from(GRAPH_LIMIT + 1).unwrap_or(u32::MAX),
                include_start: false,
                ..TraversalOptions::default()
            },
        )
        .await?;
    // The incoming traversal can emit structural edges that do not represent
    // returned nodes. The edge that reached each returned node follows any structural edges it emitted.
    let ids: std::collections::HashSet<_> =
        impact.nodes.iter().map(|node| node.id.as_str()).collect();
    let mut by_source = std::collections::HashMap::with_capacity(ids.len());
    for edge in impact.edges {
        if ids.contains(edge.source.as_str()) {
            by_source.insert(edge.source.clone(), edge);
        }
    }
    Ok(Listing::new(
        impact.nodes.into_iter().filter_map(|node| {
            by_source
                .remove(&node.id)
                .map(|edge| Relationship::new(node, edge))
        }),
        GRAPH_LIMIT,
    ))
}

async fn focus(graph: &TokenSave, root: &Path, node: Node) -> Result<Focus> {
    let ambiguous_calls = graph.db().get_ambiguous_calls_naming(&node.id).await?;
    let ambiguous_calls = Listing::new(
        ambiguous_calls.into_iter().map(|call| Ambiguity {
            name: call.reference_name,
            file: call.file_path,
            line: display_line(call.line),
            candidates: call.candidate_node_ids.len(),
        }),
        AMBIGUITY_LIMIT,
    );
    let preview = source_preview(graph, root, &node).await?;
    let complexity = Complexity {
        branches: node.branches,
        loops: node.loops,
        early_exits: node.returns,
        max_nesting: node.max_nesting,
        cognitive: node.cognitive_complexity,
        unsafe_blocks: node.unsafe_blocks,
        unchecked_calls: node.unchecked_calls,
        assertions: node.assertions,
        distinct_operators: node.distinct_operators,
        distinct_operands: node.distinct_operands,
        total_operators: node.total_operators,
        total_operands: node.total_operands,
    };
    let signature = node.signature.clone();
    Ok(Focus {
        symbol: node.into(),
        signature,
        complexity,
        preview,
        ambiguous_calls,
    })
}

async fn top_match(graph: &TokenSave, root: &Path, node: Node) -> Result<TopMatch> {
    let id = node.id.clone();
    let focus = focus(graph, root, node).await?;
    Ok(TopMatch {
        symbol: focus.symbol,
        signature: focus.signature,
        preview: focus.preview,
        complexity: focus.complexity,
        callers: callers(graph, &id).await?,
        callees: callees(graph, &id).await?,
        impact: impact(graph, &id).await?,
        impact_depth: IMPACT_DEPTH,
        ambiguous_calls: focus.ambiguous_calls,
    })
}

fn display_line(stored: u32) -> u32 {
    stored.saturating_add(1)
}

async fn source_preview(graph: &TokenSave, root: &Path, node: &Node) -> Result<Preview> {
    let Some(record) = graph.db().get_file(&node.file_path).await? else {
        return Ok(Preview::Unavailable {
            reason: "No indexed file record".into(),
        });
    };
    let path = root.join(&record.path);
    let preview = read_preview(
        root,
        &path,
        &record.content_hash,
        display_line(node.start_line),
        display_line(node.end_line),
    );
    Ok(preview.unwrap_or_else(|reason| Preview::Unavailable { reason }))
}

fn read_preview(
    root: &Path,
    path: &Path,
    indexed_hash: &str,
    start: u32,
    end: u32,
) -> std::result::Result<Preview, String> {
    let path = path
        .canonicalize()
        .map_err(|error| format!("Cannot locate indexed source: {error}"))?;
    let root = root
        .canonicalize()
        .map_err(|error| format!("Cannot locate project root: {error}"))?;
    if !path.starts_with(root) || !path.is_file() {
        return Err("Indexed source is not a regular file inside the project".into());
    }
    let size = path
        .metadata()
        .map_err(|error| format!("Cannot read indexed source: {error}"))?
        .len();
    if size > PREVIEW_BYTES {
        return Err(format!(
            "Source exceeds the {PREVIEW_BYTES}-byte verification limit"
        ));
    }
    // Decode as the indexer does, UTF-16 included, so that the hashes compare.
    let text = crate::sync::read_source_file(&path)
        .map_err(|error| format!("Cannot read indexed source: {error}"))?;
    if crate::sync::content_hash(&text) != indexed_hash {
        return Err("Source changed since indexing".into());
    }
    if start == 0 || end < start {
        return Err("Indexed line range unavailable".into());
    }
    let count = (end - start + 1) as usize;
    let mut truncated = count > PREVIEW_LINES;
    let lines: Vec<_> = text
        .lines()
        .skip((start - 1) as usize)
        .take(count.min(PREVIEW_LINES))
        .map(|line| {
            let mut chars = line.chars();
            let text = chars.by_ref().take(PREVIEW_LINE_CHARS).collect();
            truncated |= chars.next().is_some();
            text
        })
        .collect();
    if lines.is_empty() {
        return Err("Indexed line range unavailable".into());
    }
    Ok(Preview::Available {
        start_line: start,
        lines,
        truncated,
    })
}

/// Print one read-only report for the requested query.
pub async fn write_snapshot(
    project: Option<String>,
    branch: Option<&str>,
    query: &str,
) -> Result<()> {
    let query = query.trim();
    if query.is_empty() {
        return Err(TokenSaveError::Config {
            message: "Explore --json requires a non-empty query".into(),
        });
    }
    let root = crate::config::resolve_path_with_discovery(project);
    let graph = open_snapshot(&root, branch).await?;
    let index = index_context(&graph, &root, true).await?;
    let matches = search(&graph, query).await?;
    let top_match = match matches.first() {
        Some(node) => Some(top_match(&graph, &root, node.clone()).await?),
        None => None,
    };
    let matches = Listing::new(matches.into_iter().map(Symbol::from), MATCH_LIMIT);
    println!(
        "{}",
        serde_json::to_string_pretty(&ExploreReport {
            index,
            query,
            matches,
            top_match
        })?
    );
    Ok(())
}

#[cfg(feature = "tui")]
pub(crate) mod presentation {
    use std::path::Path;

    use super::constants::{DEAD_CODE_LIMIT, IMPACT_DEPTH};
    use super::{Focus, IndexContext, Listing, Preview, Relationship, Symbol, MATCH_LIMIT};
    use crate::errors::TokenSaveError;
    use tokensave_tui::{
        ExploreDetail, ExploreFailure, ExploreIndex, ExploreRelation, ExploreRequest, ExploreRow,
        ExploreUpdate,
    };

    pub(crate) async fn collect(
        root: &Path,
        branch: Option<&str>,
        revision: Option<&str>,
        request: ExploreRequest,
    ) -> Result<ExploreUpdate, ExploreFailure> {
        let graph = super::open_snapshot(root, branch)
            .await
            .map_err(|error| match error {
                TokenSaveError::Config { .. } => ExploreFailure::Unavailable(error.to_string()),
                _ => failure(error),
            })?;
        let searching = matches!(request, ExploreRequest::Search(_));
        let index: ExploreIndex = super::index_context(&graph, root, searching)
            .await
            .map_err(failure)?
            .into();
        if !searching && Some(index.revision.as_str()) != revision {
            return Err(ExploreFailure::IndexChanged);
        }
        match request {
            ExploreRequest::Search(query) => {
                let matches = super::search(&graph, &query).await.map_err(failure)?;
                Ok(ExploreUpdate::Search {
                    index,
                    matches: Listing::new(matches.into_iter().map(Symbol::from), MATCH_LIMIT)
                        .present(Into::into),
                })
            }
            ExploreRequest::Focus(id) => {
                let node = graph.get_node(&id).await.map_err(failure)?;
                let node = node.ok_or(ExploreFailure::SymbolMissing)?;
                let detail = super::focus(&graph, root, node).await.map_err(failure)?;
                Ok(ExploreUpdate::Focus(Box::new(detail.into())))
            }
            ExploreRequest::Related(id, relation) => {
                let rows = match relation {
                    ExploreRelation::Callers => super::callers(&graph, &id).await,
                    ExploreRelation::Callees => super::callees(&graph, &id).await,
                    ExploreRelation::Impact => super::impact(&graph, &id).await,
                };
                Ok(ExploreUpdate::Related(
                    rows.map_err(failure)?.present(Into::into),
                ))
            }
            ExploreRequest::DeadCode => {
                use crate::types::NodeKind;
                let mut nodes = graph
                    .find_dead_code(
                        &[
                            NodeKind::Function,
                            NodeKind::Method,
                            NodeKind::SingletonMethod,
                        ],
                        false,
                        false,
                    )
                    .await
                    .map_err(failure)?;
                // The list is cut, so the rows that stay need a fixed order.
                nodes.sort_unstable_by(|a, b| {
                    (&a.file_path, a.start_line, &a.id).cmp(&(&b.file_path, b.start_line, &b.id))
                });
                Ok(ExploreUpdate::DeadCode(
                    Listing::new(nodes.into_iter().map(Symbol::from), DEAD_CODE_LIMIT)
                        .present(Into::into),
                ))
            }
        }
    }

    fn failure(error: TokenSaveError) -> ExploreFailure {
        ExploreFailure::Error(match error {
            TokenSaveError::Config { message } => message,
            other => other.to_string(),
        })
    }

    impl From<IndexContext> for ExploreIndex {
        fn from(index: IndexContext) -> Self {
            let revision = format!(
                "{:?} {:?} {}",
                index.branch, index.last_index_at, index.sync_in_progress
            );
            let mut warnings = Vec::new();
            if let Some(warning) = index.fallback_warning {
                warnings.push(warning);
            } else if let (Some(checkout), Some(served)) = (&index.checkout_branch, &index.branch) {
                if checkout != served {
                    warnings.push(format!("Checkout {checkout} differs from the served index"));
                }
            }
            if index.sync_in_progress {
                warnings.push("Index sync in progress, so rows may be incomplete".into());
            }
            if let Some(commits) = index.commits_since_index.filter(|count| *count > 0) {
                warnings.push(format!(
                    "Index may be stale: {commits} commits since indexing"
                ));
            }
            Self {
                project: index.project,
                branch: index.branch,
                last_index_at: index.last_index_at,
                revision,
                warnings,
            }
        }
    }

    impl From<Symbol> for ExploreRow {
        fn from(symbol: Symbol) -> Self {
            // The location already displays the path. Keep the qualified
            // symbol within the file at the start of the row.
            let title = symbol
                .qualified_name
                .strip_prefix(symbol.file.as_str())
                .and_then(|suffix| suffix.strip_prefix("::"))
                .filter(|title| !title.is_empty())
                .map(str::to_owned)
                .unwrap_or(symbol.qualified_name);
            Self {
                id: symbol.id,
                title,
                location: format!("{}:{}  {}", symbol.file, symbol.line, symbol.kind),
                evidence: None,
            }
        }
    }

    #[cfg(test)]
    #[test]
    fn explore_title_keeps_the_symbol_visible_when_the_qualified_name_starts_with_a_path() {
        let file = "src/an/unusually/long/and/deep/absolute-looking/path/example.rs";
        let row: ExploreRow = Symbol {
            id: "symbol-id".to_owned(),
            qualified_name: format!("{file}::Workspace::load"),
            kind: "method",
            file: file.to_owned(),
            line: 42,
        }
        .into();
        assert_eq!(row.title, "Workspace::load");
        assert_eq!(row.location, format!("{file}:42  method"));
    }

    impl From<Relationship> for ExploreRow {
        fn from(edge: Relationship) -> Self {
            let line = edge
                .line
                .map_or_else(|| "line unavailable".into(), |line| format!("line {line}"));
            let confidence = match edge.exact {
                Some(true) => "exact",
                Some(false) => "heuristic",
                None => "provenance unavailable",
            };
            let resolver = edge
                .resolved_by
                .map_or_else(String::new, |resolver| format!(" ({resolver})"));
            let mut row = Self::from(edge.symbol);
            row.evidence = Some(format!("{} | {line} | {confidence}{resolver}", edge.kind));
            row
        }
    }

    impl From<Focus> for ExploreDetail {
        fn from(focus: Focus) -> Self {
            let symbol: ExploreRow = focus.symbol.into();
            let metrics = focus.complexity;
            let mut lines = vec![
                symbol.location,
                focus.signature.unwrap_or_else(|| "Signature unavailable".into()),
                format!("Cognitive complexity {} | Branches {} | Loops {} | Early exits {} | Nesting {}",
                    metrics.cognitive, metrics.branches, metrics.loops, metrics.early_exits, metrics.max_nesting),
                format!("Unsafe blocks {} | Unchecked calls {} | Assertions {}",
                    metrics.unsafe_blocks, metrics.unchecked_calls, metrics.assertions),
                format!("Halstead operators {}/{} distinct/total | Operands {}/{}",
                    metrics.distinct_operators, metrics.total_operators, metrics.distinct_operands, metrics.total_operands),
            ];
            match focus.preview {
                Preview::Available {
                    start_line,
                    lines: source,
                    truncated,
                } => {
                    lines.push("Source preview".into());
                    lines.extend(
                        source
                            .into_iter()
                            .zip(start_line..)
                            // The terminal drops control characters, tabs included.
                            .map(|(line, number)| {
                                format!("{number}  {}", line.replace('\t', "    "))
                            }),
                    );
                    if truncated {
                        lines.push("Source preview truncated".into());
                    }
                }
                Preview::Unavailable { reason } => {
                    lines.push(format!("Source preview unavailable: {reason}"));
                }
            }
            if !focus.ambiguous_calls.rows.is_empty() {
                lines.push("Unresolved calls naming this candidate".into());
                for call in focus.ambiguous_calls.rows {
                    lines.push(format!(
                        "{}:{}  {} ({} candidates)",
                        call.file, call.line, call.name, call.candidates
                    ));
                }
                if focus.ambiguous_calls.truncated {
                    lines.push(format!(
                        "Ambiguous call sites truncated to {}",
                        focus.ambiguous_calls.limit
                    ));
                }
            }
            Self {
                title: symbol.title,
                lines,
                impact_depth: IMPACT_DEPTH,
            }
        }
    }
}

#[cfg(all(test, feature = "tui"))]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use tokensave_tui::{ExploreFailure, ExploreRelation, ExploreRequest, ExploreUpdate};

    use super::{constants::LAST_SYNC_AT, open_snapshot, presentation::collect, TokenSave};

    #[tokio::test]
    async fn a_sync_between_reads_is_reported_and_never_enters_an_open_report() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::write(
            root.join("a.rs"),
            "fn leaf() {}\nfn caller() {\n\tleaf();\n}\n",
        )
        .unwrap();
        let graph = TokenSave::init(root).await.unwrap();
        graph.index_all().await.unwrap();

        let search = ExploreRequest::Search("leaf".into());
        let Ok(ExploreUpdate::Search { index, matches }) = collect(root, None, None, search).await
        else {
            panic!("search failed");
        };
        let id = matches.rows[0].id.clone();
        let related = || ExploreRequest::Related(id.clone(), ExploreRelation::Callers);
        let read = collect(root, None, Some(&index.revision), related()).await;
        assert!(matches!(read, Ok(ExploreUpdate::Related(rows)) if rows.rows.len() == 1));

        let search = ExploreRequest::Search("caller".into());
        let Ok(ExploreUpdate::Search { matches, .. }) = collect(root, None, None, search).await
        else {
            panic!("search failed");
        };
        let focus = ExploreRequest::Focus(matches.rows[0].id.clone());
        let Ok(ExploreUpdate::Focus(detail)) =
            collect(root, None, Some(&index.revision), focus).await
        else {
            panic!("focus failed");
        };
        assert!(
            detail.lines.contains(&"3      leaf();".to_owned()),
            "{:?}",
            detail.lines
        );

        let open = open_snapshot(root, None).await.unwrap();
        let before = open.db().get_metadata(LAST_SYNC_AT).await.unwrap();
        // The next sync, one second or more after the first.
        graph
            .db()
            .set_metadata(LAST_SYNC_AT, "4102444800")
            .await
            .unwrap();
        assert_eq!(open.db().get_metadata(LAST_SYNC_AT).await.unwrap(), before);

        for request in [
            related(),
            ExploreRequest::Focus(id.clone()),
            ExploreRequest::DeadCode,
        ] {
            let read = collect(root, None, Some(&index.revision), request).await;
            assert!(matches!(read, Err(ExploreFailure::IndexChanged)));
        }
    }
}
