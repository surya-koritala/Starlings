//! Multi-process cluster qualification in its own test binary, so its real
//! server processes never share CPU with the timing-sensitive tests of the
//! integration library (#315, #316).

#[path = "cluster_chaos.rs"]
mod cluster_chaos;
#[path = "cluster_invariants.rs"]
mod cluster_invariants;
