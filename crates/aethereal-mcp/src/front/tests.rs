//! The parts of the front a request over HTTP does not reach each case of.

use super::decoded_name;

#[test]
fn a_name_in_the_base64_form_is_decoded_and_a_plain_one_is_not() {
    // Catches the sentinel taken as the name, and a plain name run through the decoder.
    assert_eq!(decoded_name("=?base64?Zm9v?="), Some(String::from("foo")));
    assert_eq!(decoded_name("Zm9v"), Some(String::from("Zm9v")));
    assert_eq!(decoded_name("=?base64?*?="), None);
}
