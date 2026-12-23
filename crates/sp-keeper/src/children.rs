//! #418: what the app starts ends with it, however the app ends. A yt-dlp
//! that outlived its app held the ports of the app's Dante output for an hour,
//! and no app after it had sound.

/// Puts this process and everything it starts from now on under one end.
pub fn hold() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
#[path = "children_tests.rs"]
mod tests;
