// The build-time validator is tested with a known unpublished fixture supplied
// explicitly by reviewers. It does not expose a production URL or execute Ruby.
#[allow(dead_code)]
#[path = "../build_ruby_companion_macos.rs"]
mod macos;
