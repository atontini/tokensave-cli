//! Resolution must not pay for columns it never reads — #306.
//!
//! Full node loads include docstrings and signatures, which may contain large
//! initializers or documentation. The slim load drops those payloads and keeps
//! the metadata the resolver needs. Rust functions without a `self` receiver
//! keep an empty marker so the resolver can distinguish them from methods.
//! Compare the resolved edges to ensure the slim load retains the same behavior.

use tempfile::tempdir;
use tokensave::resolution::ReferenceResolver;
use tokensave::tokensave::TokenSave;

/// A project with enough cross-file structure that resolution has real work
/// to do: a trait, an impl, a caller in another file, and a re-export.
async fn indexed_project() -> (tempfile::TempDir, TokenSave) {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("src")).unwrap();

    std::fs::write(
        root.join("src").join("lib.rs"),
        "pub mod shapes;\npub mod render;\npub use shapes::Circle;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("shapes.rs"),
        r#"
pub trait Shape {
    fn area(&self) -> f64;
}

/// A circle, documented at length so the docstring column is non-trivial.
pub struct Circle {
    pub radius: f64,
}

impl Shape for Circle {
    fn area(&self) -> f64 {
        3.14159 * self.radius * self.radius
    }
}

pub const LOOKUP: [(&str, f64); 3] = [("unit", 1.0), ("double", 2.0), ("triple", 3.0)];
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("render.rs"),
        r#"
use crate::shapes::{Circle, Shape};

pub fn describe(c: &Circle) -> String {
    let a = c.area();
    format!("area {a}")
}

pub fn total(shapes: &[Circle]) -> f64 {
    shapes.iter().map(|s| s.area()).sum()
}
"#,
    )
    .unwrap();

    let cg = TokenSave::init(root).await.unwrap();
    cg.sync().await.unwrap();
    (tmp, cg)
}

/// Resolving from the slim load produces the same edges as the full load.
#[tokio::test]
async fn slim_node_load_resolves_identically_to_the_full_load() {
    let (_tmp, cg) = indexed_project().await;
    let db = cg.db();

    let unresolved = db.get_unresolved_refs().await.unwrap();

    let full = db.get_all_nodes().await.unwrap();
    let slim = db.get_all_nodes_for_resolution().await.unwrap();
    assert_eq!(
        full.len(),
        slim.len(),
        "the slim load must cover every node, not a subset"
    );
    assert!(
        !full.is_empty(),
        "precondition: the project must have nodes"
    );

    let mut edges_full = {
        let r = ReferenceResolver::from_nodes(&full);
        r.create_edges(&r.resolve_all(&unresolved).resolved)
    };
    let mut edges_slim = {
        let r = ReferenceResolver::from_nodes(&slim);
        r.create_edges(&r.resolve_all(&unresolved).resolved)
    };

    let key = |e: &tokensave::types::Edge| {
        (
            e.source.clone(),
            e.target.clone(),
            format!("{:?}", e.kind),
            e.line,
        )
    };
    edges_full.sort_by_key(key);
    edges_slim.sort_by_key(key);

    assert_eq!(
        edges_full.iter().map(key).collect::<Vec<_>>(),
        edges_slim.iter().map(key).collect::<Vec<_>>(),
        "slim and full loads must resolve to identical edges"
    );
}

#[tokio::test]
async fn slim_node_load_omits_the_unbounded_text_columns() {
    let (_tmp, cg) = indexed_project().await;
    let db = cg.db();

    let full = db.get_all_nodes().await.unwrap();
    assert!(
        full.iter()
            .any(|node| node.name == "LOOKUP" && node.signature.is_some()),
        "the fixture must supply an initializer signature to omit"
    );

    let slim = db.get_all_nodes_for_resolution().await.unwrap();
    let lookup = slim.iter().find(|node| node.name == "LOOKUP").unwrap();
    assert!(lookup.signature.is_none());
    let describe = slim.iter().find(|node| node.name == "describe").unwrap();
    assert_eq!(describe.signature.as_deref(), Some(""));
    for node in slim {
        assert!(
            node.docstring.is_none(),
            "{} loaded a docstring",
            node.qualified_name
        );
        assert!(
            node.signature.as_deref().is_none_or(str::is_empty),
            "{} loaded a full signature",
            node.qualified_name
        );
    }
}
