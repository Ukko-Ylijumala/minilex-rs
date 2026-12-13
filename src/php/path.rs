// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Paths as PHP code makes them: what `dirname()` answers, and what a path
put together with `.` comes to. For a reader that follows a
`dirname(__DIR__) . '/../x'` without running it.
*/

use std::path::PathBuf;

/**
PHP's `dirname()`: the parent, `/` for a path at the top however many
slashes it starts with, `.` for a bare name, and nothing for no path.

```
use minilex::php::path::dirname;

assert_eq!(dirname("/srv/site/web/"), "/srv/site");
assert_eq!(dirname("/srv"), "/");
assert_eq!(dirname("wp-config.php"), ".");
```
*/
pub fn dirname(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.starts_with('/') { "/".into() } else { String::new() };
    }
    match trimmed.rfind('/').map(|i| trimmed[..i].trim_end_matches('/')) {
        // only slashes stand before the name: `/name`, `//name`
        Some("") => "/".into(),
        Some(parent) => parent.to_string(),
        None => ".".into(),
    }
}

/**
A path string as PHP concatenation leaves it, tidied: repeated slashes
and `.` components dropped, `..` popped by the text alone. Symbolic
links are not known here, which is the same approximation the code that
wrote `/../` makes.

```
use std::path::Path;
use minilex::php::path::clean;

assert_eq!(clean("/srv/site/web/../wp-content//./plugins/"), Path::new("/srv/site/wp-content/plugins"));
```
*/
pub fn clean(path: &str) -> PathBuf {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            c => parts.push(c),
        }
    }
    let joined = parts.join("/");
    PathBuf::from(if absolute { format!("/{joined}") } else { joined })
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn dirname_matches_php() {
        assert_eq!(dirname("/srv/site/web"), "/srv/site");
        assert_eq!(dirname("/srv/site/web/"), "/srv/site");
        assert_eq!(dirname("/srv/site//web"), "/srv/site");
        assert_eq!(dirname("/srv"), "/");
        assert_eq!(dirname("/"), "/");
        assert_eq!(dirname("//"), "/");
        assert_eq!(dirname("a/b"), "a");
        assert_eq!(dirname("file.php"), ".");
        assert_eq!(dirname(""), "");
        assert_eq!(dirname("//wp-config.php"), "/");
        assert_eq!(dirname("///a//"), "/");
        assert_eq!(dirname("a//b"), "a");
        assert_eq!(dirname("//a/b"), "//a");
    }

    #[test]
    fn clean_cases() {
        assert_eq!(clean("/a//b/./c/"), Path::new("/a/b/c"));
        assert_eq!(clean("/a/b/../c"), Path::new("/a/c"));
        assert_eq!(clean("/../a"), Path::new("/a"));
        assert_eq!(clean("a/../../b"), Path::new("../b"));
        assert_eq!(clean("../../a"), Path::new("../../a"));
        assert_eq!(clean("/"), Path::new("/"));
        assert_eq!(clean(""), Path::new(""));
    }
}
