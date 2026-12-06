//! SAP ABAP through the CLI (#1355): the `lang-abap` feature reaches
//! tokensave-core, `.abap` files are indexed, and calls resolve across
//! files. Extraction itself is tested in tokensave-core.

#![cfg(feature = "lang-abap")]

use std::fs;

use tempfile::TempDir;
use tokensave::tokensave::TokenSave;
use tokensave::types::{EdgeKind, NodeKind};

const CLASS_SOURCE: &str = "\
CLASS zcl_mailer DEFINITION PUBLIC INHERITING FROM zcl_base.
  PUBLIC SECTION.
    METHODS send.
ENDCLASS.
CLASS zcl_mailer IMPLEMENTATION.
  METHOD send.
    CALL FUNCTION 'Z_SEND_MAIL'.
  ENDMETHOD.
ENDCLASS.
";

const FUNCTION_SOURCE: &str = "\
FUNCTION z_send_mail.
ENDFUNCTION.
";

#[tokio::test]
async fn abap_sources_are_indexed_and_calls_resolve() {
    let dir = TempDir::new().expect("temp dir");
    let src = dir.path().join("src");
    fs::create_dir_all(&src).expect("create src");
    fs::write(src.join("zcl_mailer.clas.abap"), CLASS_SOURCE).expect("write class");
    fs::write(src.join("zfg_mail.fugr.z_send_mail.abap"), FUNCTION_SOURCE)
        .expect("write function module");

    let cg = TokenSave::init(dir.path()).await.expect("init");
    cg.index_all().await.expect("index");
    let nodes = cg.get_all_nodes().await.expect("nodes");
    let find = |kind: NodeKind, name: &str| {
        nodes
            .iter()
            .find(|n| n.kind == kind && n.name == name)
            .unwrap_or_else(|| panic!("no {kind:?} named {name}"))
            .id
            .clone()
    };
    find(NodeKind::Class, "zcl_mailer");
    let send = find(NodeKind::Method, "send");
    let send_mail = find(NodeKind::Function, "z_send_mail");

    let edges = cg.get_all_edges().await.expect("edges");
    assert!(
        edges
            .iter()
            .any(|e| e.kind == EdgeKind::Calls && e.source == send && e.target == send_mail),
        "CALL FUNCTION 'Z_SEND_MAIL' resolves to the function module"
    );
}
