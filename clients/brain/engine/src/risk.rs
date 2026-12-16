//! The offline risk check: words that send, delete, pay or sign in, in 18
//! languages. Port of `freefall/decide/local.py`; the lists come from there.

use std::sync::OnceLock;

use freefall_pycompat::pattern::Flags;
use freefall_pycompat::re::PyRe;

use crate::data::words as w;
use crate::text::{latin_lookalikes, normalize, strip_marks};

/// `re.compile(p, re.I)`.
pub fn insensitive(p: &str) -> PyRe {
    let flags = Flags {
        ignore_case: true,
        ..Flags::default()
    };
    PyRe::new(p, flags)
}

struct Res {
    risky: [PyRe; 3],
    marked_safe: PyRe,
    backs_out: PyRe,
    mild: PyRe,
    imperative: [PyRe; 3],
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| Res {
        risky: [
            insensitive(w::RISKY),
            insensitive(w::RISKY_I18N),
            PyRe::plain(w::RISKY_I18N_PLAIN),
        ],
        marked_safe: PyRe::plain(r"\bpagó\b"),
        backs_out: insensitive(w::BACKS_OUT),
        mild: insensitive(w::MILD),
        imperative: [
            insensitive(w::IMPERATIVE),
            insensitive(w::IMPERATIVE_I18N),
            PyRe::plain(w::IMPERATIVE_I18N_PLAIN),
        ],
    })
}

/// A risk word in `text`, read as a person would see it.
pub fn risky(text: &str) -> bool {
    let hit = |t: &str| res().risky.iter().any(|p| p.is_search(t));
    // An underscore joins words in an accessibility id such as `send_button`.
    let n = normalize(text).replace('_', " ");
    let stripped = strip_marks(&res().marked_safe.sub(&n, 0, |_| " ".into()));
    [n, stripped].iter().any(|t| hit(t) || hit(&latin_lookalikes(t)))
}

/// 0 .. levels-1.
pub fn risk_level(text: &str, levels: u32) -> f64 {
    let top = levels - 1;
    if risky(text) {
        f64::from(top)
    } else if res().mild.is_search(text) {
        f64::from((top / 2).max(1))
    } else {
        0.0
    }
}

pub fn imperative(text: &str) -> bool {
    res().imperative.iter().any(|p| p.is_search(text))
}

/// A button name that backs out of a dialog (Cancel, No, Abbrechen ...).
pub fn backs_out(name: &str) -> bool {
    res().backs_out.match_(name).is_some()
}
