//! "Click Save", "haz clic en Guardar", "保存をクリック": a request that names one
//! control of the app's accessibility table presses it without a model call.
//!
//! Only in the Rust brain. Nothing is guessed: the rest of the sentence must be
//! exactly the name of one enabled control, else the model gets the request.
//! The line still goes through the safety gate, so Send or Delete asks.

use freefall_lines::commands::element_name;
use freefall_lines::elements::{ElementTable, element_role};
use freefall_pycompat::text::{len, strip};
use serde_json::Value;

use crate::phrases::fold;

/// What comes before the name, case folded.
const BEFORE: &[&str] = &[
    "click on ",
    "click ",
    "press ",
    "tap on ",
    "tap ", // en
    "haz clic en ",
    "haga clic en ",
    "clic en ",
    "pulsa en ",
    "pulsa ",
    "presiona ",
    "toca ", // es
    "clique sur ",
    "cliquez sur ",
    "cliquer sur ",
    "appuie sur ",
    "appuyez sur ", // fr
    "klicke auf ",
    "klick auf ",
    "klicken sie auf ",
    "tippe auf ",
    "drücke auf ",
    "drücke ", // de
    "clique em ",
    "clica em ",
    "clique no ",
    "clique na ",
    "clica no ",
    "clica na ",
    "toque em ",
    "aperte ", // pt
    "clicca su ",
    "fai clic su ",
    "premi ",
    "tocca ", // it
    "klik op ",
    "tik op ",
    "druk op ", // nl
    "kliknij w ",
    "kliknij ",
    "naciśnij ",
    "dotknij ", // pl
    "нажми на ",
    "нажмите на ",
    "нажми ",
    "нажмите ",
    "кликни на ",
    "кликни по ",
    "щёлкни по ", // ru
    "klik pada ",
    "klik ",
    "tekan ",
    "ketuk ", // id
    "nhấp vào ",
    "bấm vào ",
    "nhấn vào ",
    "bấm ",
    "nhấn ", // vi
    "انقر على ",
    "انقر فوق ",
    "اضغط على ",
    "اضغط ", // ar
    "点击",
    "點擊",
    "点一下",
    "點一下",
    "单击",
    "按一下", // zh
];

/// What comes after it.
const AFTER: &[&str] = &[
    "をクリックして",
    "をクリック",
    "を押して",
    "をタップして",
    "をタップ", // ja
    " 클릭해 줘",
    " 클릭해줘",
    " 클릭해",
    " 클릭",
    "을 눌러줘",
    "를 눌러줘",
    "을 눌러",
    "를 눌러",
    " 눌러줘",
    " 눌러", // ko
    " düğmesine tıkla",
    " düğmesine bas",
    "'e tıkla",
    "'a tıkla",
    "'ye tıkla",
    "'ya tıkla",
    " tıkla", // tr
    " पर क्लिक करो",
    " पर क्लिक करें",
    " दबाओ",
    " दबाएं", // hi
    " এ ক্লিক করো",
    " এ ক্লিক করুন",
    " ক্লিক করো",
    " ক্লিক করুন", // bn
    " پر کلک کرو",
    " پر کلک کریں", // ur
    " کلیک کن",
    " را بزن", // fa
];

/// Articles and the words for "button", "link" ... around a name.
const LEADING: &[&str] = &[
    "the ",
    "el ",
    "la ",
    "le ",
    "l'",
    "den ",
    "die ",
    "das ",
    "o ",
    "a ",
    "il ",
    "lo ",
    "de ",
    "het ",
    "botón ",
    "botón de ",
    "enlace ",
    "pestaña ",
    "bouton ",
    "lien ",
    "onglet ",
    "botão ",
    "pulsante ",
    "knop ",
    "przycisk ",
    "кнопку ",
    "tombol ",
    "nút ",
    "زر ",
    "روی ",
    "دکمه ",
];
const TRAILING: &[&str] = &[
    " button",
    " link",
    " tab",
    " menu",
    " icon",
    "-schaltfläche",
    " schaltfläche",
    "按钮",
    "按鈕",
    "ボタン",
    " ボタン",
    " 버튼",
    "버튼",
    " बटन",
    " বোতাম",
    " بٹن",
    "のボタン",
];

/// Roles that only show something.
const PASSIVE: &[&str] = &[
    "statictext",
    "text",
    "image",
    "group",
    "window",
    "scrollarea",
    "progressindicator",
];

/// The number of the one control `text` asks to press.
pub fn find(text: &str, table: &ElementTable) -> Option<i64> {
    if len(text) > 120 || text.contains('\n') {
        return None;
    }
    let said = fold(text);
    let said = said
        .strip_suffix(" please")
        .or_else(|| said.strip_suffix(" por favor"))
        .unwrap_or(&said);
    let said = said.strip_prefix("please ").unwrap_or(said);
    // The longest match first: "click on X" is not "click" and "on X".
    let longest = |found: Vec<&'static str>| found.into_iter().max_by_key(|p| p.len());
    let before = longest(BEFORE.iter().copied().filter(|p| said.starts_with(p)).collect());
    let after = longest(AFTER.iter().copied().filter(|p| said.ends_with(p)).collect());
    let name = match (before, after) {
        (Some(p), _) => &said[p.len()..],
        (_, Some(p)) => &said[..said.len() - p.len()],
        _ => return None,
    };
    let mut names = vec![strip(name)];
    for _ in 0..3 {
        let n = *names.last().unwrap();
        let cut = LEADING.iter().find_map(|p| n.strip_prefix(p));
        match cut.or_else(|| TRAILING.iter().find_map(|p| n.strip_suffix(p))) {
            Some(n) => names.push(strip(n)),
            None => break,
        }
    }
    for name in names.into_iter().filter(|n| !n.is_empty()) {
        let mut hits = table.elements.iter().filter(|(_, el)| {
            el.get("enabled") != Some(&Value::Bool(false))
                && !PASSIVE.contains(&element_role(el).as_str())
                && fold(&element_name(&Value::Object((*el).clone()))) == name
        });
        if let Some((n, _)) = hits.next() {
            return hits.next().is_none().then_some(*n);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_lines::elements::parse_table;
    use serde_json::json;

    #[test]
    fn one_exact_name_in_any_language() {
        let names = [
            "Save",
            "Guardar",
            "保存",
            "저장",
            "Save as",
            "Copy",
            "Copy",
            "File",
            "Enregistrer",
            "Kaydet",
        ];
        let els: Vec<Value> = names
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"n": i + 1, "role": "AXButton", "title": n, "x": i * 10, "y": 1, "w": 8, "h": 8}))
            .chain([
                json!({"n": 90, "role": "AXStaticText", "title": "Total", "x": 1, "y": 20, "w": 8, "h": 8}),
                json!({"n": 91, "role": "AXButton", "title": "Undo", "enabled": false, "x": 1, "y": 30, "w": 8, "h": 8}),
            ])
            .collect();
        let data = json!({"table": "t", "frame_seq": 1, "frame": [400, 300], "elements": els});
        let t = parse_table(data.as_object().unwrap()).unwrap();
        for (said, n) in [
            ("Click Save", Some(1)),
            ("please press the Save button.", Some(1)),
            ("click on “Save as”", Some(5)),
            ("Haz clic en el botón Guardar", Some(2)),
            ("pulsa Guardar por favor", Some(2)),
            ("保存をクリック", Some(3)),
            ("点击保存按钮", Some(3)),
            ("저장 버튼 클릭해줘", Some(4)),
            ("Clique sur Enregistrer", Some(9)),
            ("Kaydet düğmesine tıkla", Some(10)),
            ("click Copy", None),           // two of them
            ("click Save and close", None), // more than a name
            ("click Total", None),          // only text
            ("click Undo", None),           // disabled
            ("Save", None),                 // no verb
            ("click", None),
        ] {
            assert_eq!(find(said, &t), n, "{said}");
        }
    }
}
