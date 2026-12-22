# Code Atlas round 2 (R16.1): what changed and what is still open

Follows `2026-12-22-code-atlas-usability-design.md`. Written for whoever continues the Brain Map, person or agent. The R16 design stands (folder overview, folder focus, one-hop file lens, 3D inside the brain volume); these decisions replace parts of it.

## Decisions that replace R16

| R16 | R16.1 | Why |
|---|---|---|
| Folder = first ≤3 path segments (`moduleKeyForPath`) | `partitionCodeFiles(files)`, at most 24 groups | A 2,000-file monorepo gave 120 labels, 591 overlapping pairs |
| Positions from the filtered list | Positions from the full index | Typing in the filter reshuffled the map |
| Module labels always shown | Hidden when no free spot; hover brings them back | Stacked labels cannot be read |
| `Selected` draws nothing until a file is selected | It also draws the links of the hovered folder or file | The overview showed 12 unconnected dots |
| All neighbours of a file | 28 strongest; `All` shows every one | `store.rs` has 69 neighbours |
| Calls through `code_edges.to_symbol` | Calls by name, resolved in `code_graph_data` | 42% of the links were wrong, and edits deleted correct ones |

## Rules to keep

- Get folder keys from `moduleKeyFor(files, id)` or `partitionCodeFiles`, always with the **full** `code.files`, never with a filtered list.
- A missing link is better than an invented one. Extend `resolve_call_target` only with evidence such as an import.
- Do not put hover in React state: a folder row can sit in a list of 2,000. Use `hoverRef`.
- Anything that animates must call `wake()`, or it runs at the idle frame rate.
- `this.safe` in `BrainScene` holds canvas coordinates of the free rectangle (`right` and `bottom` are positions, not insets). `framePair` once mixed the two and threw the brain off screen; `atlas memories` in `atlas.spec.ts` now checks that both ends stay in the free area.
- The link counter counts file links in both numbers. A folder line stands for all file links between its two folders.

## Open ideas

- Resolve Rust imports between workspace crates (`use cortex_core::store::…`). The 8 removed links that looked genuine all need this.
- Colour folders by recent change or by open dead ends, for single-language repos where every dot is orange.
- `code_edges.to_symbol` is still written but the map no longer reads it.

## Tests

`apps/desktop/tests/atlas.spec.ts` (grouping, layout, hover, memories, stable filter, narrow 1024×768/800×700 panel clearance, panel and zoom) and five new cases in `crates/core/tests/code_graph.rs` (including Python `.pyi` stubs and test paths sharing the index's rules). Playwright 21/21 (adds brain-envelope containment for module, folder-file and ego layouts), `code_graph` 10/10, full workspace 406 passed / 0 failed / 1 ignored.
