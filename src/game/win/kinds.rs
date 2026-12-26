//! What an H.264 encoder has put into its data.

/// The kinds of the parts of an H.264 picture, up to the first with contents:
/// 7 and 8 say how to read it, 5 is a key picture, 1 any other.
pub fn kinds(data: &[u8]) -> Vec<u8> {
    let mut found = Vec::new();
    for at in 3..data.len() {
        if data[at - 3..at] == [0, 0, 1] {
            found.push(data[at] & 0x1f);
            if matches!(found.last(), Some(1 | 5)) {
                break;
            }
        }
    }
    found
}
