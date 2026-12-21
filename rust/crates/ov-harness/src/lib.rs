//! OpenVidia native harness: a Rust desktop runtime like herdr with the
//! TeamSwarm engine natively ported and the multi-provider OpenVidia engine
//! embedded as the model bridge.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod allerte;
pub mod attesa_hc;
pub mod bacheca;
pub mod bench;
pub mod bench_dati;
pub mod bozza;
pub mod caselle;
pub mod cli;
pub mod compiti_generali;
pub mod complessita;
pub mod config;
pub mod esiti;
pub mod extras;
pub mod formale;
pub mod gabbia;
pub mod grafo;
pub mod guard;
pub mod harness2;
pub mod lezioni;
pub mod limiti;
pub mod memoria;
pub mod messaggi;
pub mod model;
pub mod nomi;
pub mod order;
pub mod ottimizza;
pub mod paths;
pub mod premi;
pub mod progetto;
pub mod provider;
pub mod pubblici;
pub mod regia;
pub mod ripresa;
pub mod round;
pub mod runtime;
pub mod scoperta;
pub mod select;
pub mod server;
pub mod sha256;
pub mod sonda;
pub mod state;
pub mod status;
pub mod storico;
pub mod swarm;
pub mod ui;
pub mod vivo;
pub mod vote;
pub mod worker;
