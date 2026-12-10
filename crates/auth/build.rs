// `sqlx::migrate!` embeds the SQL at compile time; without this, editing a
// migration would not rebuild the crate, and the binary would carry the old
// schema (and fail its checksum against the database).
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
