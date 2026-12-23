//! Addresses of players in the log.

use std::borrow::Cow;
use std::fmt::{Display, Formatter};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};

const HIDDEN: &str = "<hidden>";

/// Follows the setting `scrub_ips`.
static HIDE: AtomicBool = AtomicBool::new(true);

/// Takes the setting over from the server configuration.
pub fn set_hidden_in_log(hide: bool) {
    HIDE.store(hide, Ordering::Relaxed);
}

struct Logged<T>(T);

impl<T: Display> Display for Logged<T> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        if HIDE.load(Ordering::Relaxed) {
            formatter.write_str(HIDDEN)
        } else {
            self.0.fmt(formatter)
        }
    }
}

/// The address of a player the way it may stand in the log. Every line with one uses this.
pub fn logged<T: Display>(address: T) -> impl Display {
    Logged(address)
}

/// Text somebody typed, for the log and without the addresses in it.
pub fn hide_addresses(line: &str) -> Cow<'_, str> {
    if HIDE.load(Ordering::Relaxed) {
        without_addresses(line)
    } else {
        Cow::Borrowed(line)
    }
}

fn without_addresses(line: &str) -> Cow<'_, str> {
    let mut shown = String::new();
    let mut copied = 0;
    let mut start = 0;
    for word in line.split_inclusive(|letter: char| !is_part_of_address(letter)) {
        let end = start + word.len();
        let word = word.trim_end_matches(|letter| !is_part_of_address(letter));
        if let Some((from, to)) = address_in(word) {
            shown.push_str(&line[copied..start + from]);
            shown.push_str(HIDDEN);
            copied = start + to;
        }
        start = end;
    }
    if copied == 0 {
        return Cow::Borrowed(line);
    }
    shown.push_str(&line[copied..]);
    Cow::Owned(shown)
}

const fn is_part_of_address(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || letter == '.' || letter == ':'
}

/// Where the address in a word is. There can be a label in front and the end of a sentence behind.
fn address_in(word: &str) -> Option<(usize, usize)> {
    let sentence = word.trim_end_matches(['.', ':']);
    let is_address = |text: &str| text.parse::<IpAddr>().is_ok();
    if let Some(text) = [word, sentence].into_iter().find(|text| is_address(text)) {
        return Some((0, text.len()));
    }
    let mut from = 0;
    for part in sentence.split(':') {
        let to = from + part.len();
        if part.parse::<Ipv4Addr>().is_ok() {
            return Some((from, to));
        }
        from = to + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::without_addresses;

    #[test]
    fn a_command_in_the_log_has_no_address() {
        assert_eq!(
            without_addresses("ban-ip 203.0.113.7 griefing at 12:30"),
            "ban-ip <hidden> griefing at 12:30"
        );
        assert_eq!(
            without_addresses("pardon-ip 2001:db8::7"),
            "pardon-ip <hidden>"
        );
        assert_eq!(
            without_addresses(
                "ban Bob alt of 203.0.113.7, (ip:203.0.113.8:25565) and [2001:db8::7]."
            ),
            "ban Bob alt of <hidden>, (ip:<hidden>:25565) and [<hidden>]."
        );
        assert_eq!(
            without_addresses("tp 1.5 2 3 at 12:30"),
            "tp 1.5 2 3 at 12:30"
        );
    }
}
