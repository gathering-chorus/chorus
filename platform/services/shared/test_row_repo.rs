// @domain: tests
// #5090 AC4 — the one rule for which repository a Test row belongs to, for the crates that
// write Test rows (chorus-crawl) and the ones that read them (werk-test). Include it inside a module:
//     mod test_row_repo { include!("../../shared/test_row_repo.rs"); }
// A Test row carries no repository (Silas 2026-12-06: a copy would drift). Its repository is
// inFile -> File.inRepository, read from `file_repo` (File row name -> repository name). A row
// whose file the index does not know belongs to the home pass, the same rule as a File row that
// names no repository (chorus-crawl code_run::row_in_pass).

/// The File row name an inFile value points at: the door serves the edge as
/// `code-file-<name>`, the File row's own name is `<name>`.
pub fn in_file_key(in_file: &str) -> &str {
    in_file.strip_prefix("code-file-").unwrap_or(in_file)
}

/// Does a pass over `repo` take this Test row? `home_pass` is true for Chorus's own pass.
pub fn in_pass(in_file: &str, file_repo: &std::collections::HashMap<String, String>, repo: &str, home_pass: bool) -> bool {
    match file_repo.get(in_file_key(in_file)) {
        Some(owner) => owner == repo,
        None => home_pass,
    }
}
