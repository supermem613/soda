# Anti-slop fixture contracts

Each directory contains a `bad.rs` shape that the future dev-only semantic
checker must reject and a `good.rs` shape that it must accept. The snippets are
clean-room examples written for this repository. They do not copy the
TypeScript vendor implementation. The `architecture` fixtures cover source
boundaries that keep child-process execution and environment configuration out
of the Rust product.
