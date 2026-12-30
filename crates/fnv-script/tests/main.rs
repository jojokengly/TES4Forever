//! Consolidated integration test binary (explicit module list, zero `build.rs` so
//! editing any file under `tests/` never invalidates the library crate or downstream
//! engine crates).

mod classic_extender;
mod compile;
mod decode;
mod degree_trig;
mod inline_call_operand_edges;
mod inline_call_operands;
mod inline_decl_parens;
mod mod_top_level_continue;
mod nesting_limits;
mod oblivion_scripts;
mod string_index_assign;
mod unary_bitwise_not;
mod units;
mod vm;
mod vm_run_overhead;
mod vm_statement_cost;
mod w6d_anh_parity;
mod w6d_vm_jip_parity;
mod w6d_vm_parity;

#[test]
fn every_test_file_is_built() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let main_src = std::fs::read_to_string(dir.join("tests/main.rs")).unwrap();
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    let mods: Vec<&str> = main_src
        .lines()
        .filter_map(|l| l.trim().strip_prefix("mod ")?.strip_suffix(';'))
        .collect();
    let own: Vec<&str> = manifest
        .lines()
        .filter_map(|l| l.trim().strip_prefix("path = \"tests/")?.strip_suffix(".rs\""))
        .collect();
    for entry in std::fs::read_dir(dir.join("tests")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        if stem == "main" {
            continue;
        }
        assert!(
            mods.contains(&stem.as_str()) ^ own.contains(&stem.as_str()),
            "tests/{stem}.rs must be in exactly one of tests/main.rs or [[test]] in Cargo.toml"
        );
    }
}
