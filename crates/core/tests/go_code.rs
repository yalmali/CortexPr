//! Go: definitions with the type they belong to, and links between files
//! through the module name in `go.mod`.

use std::fs;

use cortex_core::api::code_graph_data;
use cortex_core::{CorePaths, Store};

const SERVER: &str = r#"// Package server answers requests.
package server

import (
	"errors"
	db "example.com/shop/internal/store" // the database
)

// ErrClosed says that nothing more is taken.
var ErrClosed = errors.New("closed")

const maxLines = 10

// Server holds the open connections.
type Server struct {
	rows *db.Rows
}

type (
	// Handler answers one request.
	Handler interface {
		// Handle does it.
		Handle(path string) error
	}
	Names []string
)

// Start listens on the port.
func (s *Server) Start(port int) error {
	return db.LoadRows(port)
}

func (l List[T]) Size() int { return helper(l) }

func NewServer() *Server { return &Server{} }
"#;

#[test]
fn go_is_read_and_linked() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let root = dir.path().join("proj");
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(
        "back/go.mod",
        "module example.com/shop // the shop\n\ngo 1.24\n",
    );
    write("back/server/server.go", SERVER);
    write(
        "back/server/list.go",
        "package server\n\nfunc helper(x any) int { return 1 }\n",
    );
    write(
        "back/internal/store/rows.go",
        "package store\n\ntype Rows struct{}\n\nfunc LoadRows(n int) error { return nil }\n",
    );
    write(
        "other/rows.go",
        "package other\n\nfunc LoadRows(n int) error { return nil }\nfunc helper() {}\n",
    );
    let project = store.ensure_project_at(&root).unwrap().id;
    store.index_code(&project).unwrap();

    let file = "back/server/server.go";
    let symbols = store.code_symbols_in_file(&project, file, 50).unwrap();
    let seen: Vec<String> = symbols
        .iter()
        .map(|hit| {
            let s = &hit.symbol;
            let owner = s.parent.as_deref().map(|p| format!("{p}."));
            format!("{} {}{}", s.kind, owner.unwrap_or_default(), s.name)
        })
        .collect();
    assert_eq!(
        seen,
        [
            "variable ErrClosed",
            "constant maxLines",
            "struct Server",
            "interface Handler",
            "method Handler.Handle",
            "type Names",
            "method Server.Start",
            "method List.Size",
            "function NewServer",
        ]
    );
    let hits = store
        .search_code(&project, "which method listens on the port", None, None, 3)
        .unwrap();
    assert_eq!(hits[0].symbol.name, "Start");
    let block = store
        .read_code_symbol(&project, &hits[0].symbol.id)
        .unwrap();
    assert!(
        block.body.starts_with("func (s *Server) Start"),
        "{}",
        block.body
    );

    // Two files define `LoadRows` and two `helper`; the import and the folder
    // decide which one is meant.
    let graph = code_graph_data(&store, &project).unwrap();
    let mut links: Vec<(String, String)> = graph
        .edges
        .iter()
        .map(|e| (e.source.clone(), e.target.clone()))
        .collect();
    links.sort();
    let server = "code:back/server/server.go".to_string();
    assert_eq!(
        links,
        [
            (server.clone(), "code:back/internal/store/rows.go".into()),
            (server, "code:back/server/list.go".into()),
        ]
    );
}
