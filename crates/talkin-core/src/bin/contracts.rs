fn main() -> std::io::Result<()> {
    std::fs::write(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/contracts/index.ts"
        ),
        talkin_core::typescript(),
    )
}
