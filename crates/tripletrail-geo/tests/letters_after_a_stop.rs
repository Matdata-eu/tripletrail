//! A call that stops while the letters are made for the first time leaves them whole. A file of its
//! own, since that happens once in a process.

use oxigraph::model::{Literal, Term};
use std::sync::Arc;
use tripletrail_geo::cancel::Control;
use tripletrail_geo::{function_table, limited};

#[test]
fn letters_have_a_value_after_a_call_that_stopped() {
    let (_, letters) = function_table()
        .into_iter()
        .find(|(name, _)| name.as_str().ends_with("#ST_Letters"))
        .unwrap();
    let text: Term = Literal::new_simple_literal("Ab").into();
    let call = |stop: bool| {
        let control = Control::new(Arc::new(move || stop));
        limited(control, || letters(std::slice::from_ref(&text))).flatten()
    };
    call(true);
    assert!(call(false).is_some());
}
