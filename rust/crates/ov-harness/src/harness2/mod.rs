// SPDX-License-Identifier: Apache-2.0
// Ported from Harness² (Google Research), https://github.com/google-research/harness2
// commit 6868817518876de8fd170c6a8354daca273b6191, Copyright Google LLC, Apache-2.0.
//! Port in Rust of the Harness² method (Google Research, Apache-2.0):
//! recursive agent harnessing with Propose–Probe–Compose, a per-domain
//! experience library, budget identity R=4k/P=3k, blind selection and
//! reflection. The TeamSwarm core stays independent of the execution
//! substrate: adapters and proposers are traits injected here.
//!
//! Source: https://github.com/google-research/harness2
//! Commit: 6868817518876de8fd170c6a8354daca273b6191
//! Copyright Google LLC. Licensed under the Apache License, Version 2.0;
//! the full license text is in `harness2/LICENSE` and the notice in
//! `harness2/NOTICE`. This is an independent Rust port, not an official
//! Google product.

pub mod context;
pub mod ledger;
pub mod library;
pub mod prompts;
pub mod recursion;
pub mod selection;
pub mod tree;
