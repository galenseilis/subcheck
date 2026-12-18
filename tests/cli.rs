use std::fs;
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_subcheck"))
}

#[test]
fn cli_text_digits_with_custom_cmd() {
    let out = bin()
        .args([
            "--text",
            "a12b345c",
            "--cmd",
            "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'",
            "--offsets",
        ])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout, "1:3:12\n4:7:345\n");
}

#[test]
fn cli_json_output_format() {
    let out = bin()
        .args([
            "--text",
            "a12b345c",
            "--cmd",
            "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'",
            "-f",
            "json",
        ])
        .output()
        .expect("run binary");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout,
        "[{\"start\":1,\"end\":3,\"text\":\"12\"},{\"start\":4,\"end\":7,\"text\":\"345\"}]\n"
    );
}

#[test]
fn cli_reads_file() {
    let dir = std::env::temp_dir().join(format!("subcheck-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("input.txt");
    fs::write(&path, "a12b3").unwrap();

    let out = bin()
        .args([
            path.to_str().unwrap(),
            "--cmd",
            "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'",
            "--offsets",
        ])
        .output()
        .expect("run binary");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout, "1:3:12\n4:5:3\n");

    let _ = fs::remove_file(&path);
    let _ = fs::remove_dir(&dir);
}

#[test]
fn cli_builtin_json_parser() {
    let out = bin()
        .args(["--text", "{\"a\": 1} xx [2]", "-p", "json", "--offsets"])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    // Should find the two maximal JSON values.
    assert!(stdout.contains("{\"a\": 1}"));
    assert!(stdout.contains("[2]"));
}

#[test]
fn cli_bash_parser_smoke() {
    // bash should be available on Linux CI/dev environments used for this repo.
    let out = bin()
        .args([
            "--text",
            "echo hi; if then fi; echo ok",
            "-p",
            "bash",
            "--offsets",
        ])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("echo hi; i"));
    assert!(stdout.contains("f then fi; echo ok"));
}

#[test]
fn cli_python_parser_works_without_python_on_path() {
    let mut cmd = bin();
    let out = cmd
        .args([
            "--text",
            "x = 1\nprint(x)\n",
            "-p",
            "python-ast",
            "--offsets",
        ])
        .env("PATH", "")
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("x = 1\\nprint(x)\\n"));
}

#[test]
fn cli_python_compile_parser_works_without_python_on_path() {
    let mut cmd = bin();
    let invalid = cmd
        .args([
            "--text",
            "return 1\n",
            "-p",
            "python-bytecode-compile",
            "--offsets",
        ])
        .env("PATH", "")
        .output()
        .expect("run binary");
    assert!(
        invalid.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&invalid.stderr)
    );
    let stdout = String::from_utf8(invalid.stdout).unwrap();
    assert!(!stdout.contains("return 1\\n"));

    let mut cmd = bin();
    let valid = cmd
        .args([
            "--text",
            "x = 1\nprint(x)\n",
            "-p",
            "python-bytecode-compile",
            "--offsets",
        ])
        .env("PATH", "")
        .output()
        .expect("run binary");
    assert!(
        valid.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&valid.stderr)
    );
    let stdout = String::from_utf8(valid.stdout).unwrap();
    assert!(stdout.contains("x = 1\\nprint(x)\\n"));
}

#[test]
fn cli_javascript_parser_works_without_node_on_path() {
    let mut cmd = bin();
    let out = cmd
        .args([
            "--text",
            "const answer = 42;\n\nconst = ;\n",
            "-p",
            "javascript",
            "--offsets",
        ])
        .env("PATH", "")
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("const answer = 42;"));
}

#[test]
fn cli_threads_arg_works() {
    let out = bin()
        .args([
            "--text",
            "a12b345c",
            "--cmd",
            "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'",
            "--offsets",
            "--threads",
            "1",
        ])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout, "1:3:12\n4:7:345\n");
}

#[test]
fn cli_toml_parser_smoke_when_available() {
    let has_py = std::process::Command::new("sh")
        .args(["-c", "command -v python3 >/dev/null 2>&1 && python3 -c 'import sys; sys.exit(0 if sys.version_info >= (3,11) else 1)' >/dev/null 2>&1 || python3 -c 'import tomli' >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_py {
        eprintln!("skipping TOML CLI smoke test (no Python TOML parser available)");
        return;
    }

    let out = bin()
        .args([
            "--text",
            "title = \"ok\"\n[broken\n",
            "-p",
            "toml",
            "--offsets",
        ])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("title = \"ok\""));
}

#[test]
fn cli_r_parser_smoke_when_available() {
    // R may not be installed in all environments; skip gracefully if missing.
    let has_r = std::process::Command::new("sh")
        .args(["-c", "command -v Rscript >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_r {
        eprintln!("skipping R parser smoke test (Rscript not installed)");
        return;
    }

    let out = bin()
        .args(["--text", "x <- 1 + 2\ny <- (\n", "-p", "r", "--offsets"])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("x <- 1 + 2"));
}

#[test]
fn cli_min_len_filter() {
    let out = bin()
        .args([
            "--text",
            "a12b345c",
            "--cmd",
            "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'",
            "--min-len",
            "3",
            "--offsets",
        ])
        .output()
        .expect("run binary");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout, "4:7:345\n");
}

#[test]
fn cli_json_output_escapes_text() {
    let out = bin()
        .args([
            "--text",
            "a\nb",
            "--cmd",
            "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s==\"a\\n\" else 1)'",
            "-f",
            "json",
        ])
        .output()
        .expect("run binary");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout, "[{\"start\":0,\"end\":2,\"text\":\"a\\n\"}]\n");
}

fn command_available(program: &str, args: &[&str]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
}

#[test]
fn cli_c_parser_smoke_when_available() {
    if !command_available("gcc", &["--version"]) {
        eprintln!("skipping c cli smoke test (gcc not available)");
        return;
    }
    let out = bin()
        .args([
            "--text",
            "int main(void){return 0;} BROKEN(",
            "-p",
            "c",
            "--offsets",
        ])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("int main(void){return 0;}"));
}

#[test]
fn cli_cpp_parser_smoke_when_available() {
    if !command_available("g++", &["--version"]) {
        eprintln!("skipping cpp cli smoke test (g++ not available)");
        return;
    }
    let out = bin()
        .args([
            "--text",
            "int main(){return 0;} class {",
            "-p",
            "cpp",
            "--offsets",
        ])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("int main(){return 0;}"));
}

#[test]
fn cli_python_alias_names_work() {
    let out = bin()
        .args(["--text", "import os\nBROKEN(", "-p", "python", "--offsets"])
        .output()
        .expect("run binary");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("import os"));
}
