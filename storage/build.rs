//! Rebuild when a migration is added, removed or edited, so `sqlx::migrate!`
//! embeds the current set rather than the one seen at the last compile.

fn main() {
    println!("cargo:rerun-if-changed=../migrations");
}
