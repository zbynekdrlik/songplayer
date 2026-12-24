//! A page's own CSS: the operator's rules over the page's.

/// The script that gives the document `css`, in place of what it gave
/// before. A sheet of the document's own list: it needs no element, so it is
/// there before the first one is, comes after the page's own sheets, and the
/// page's content policy does not refuse it.
pub fn script(css: &str) -> String {
    let css = serde_json::Value::from(css);
    format!(
        "(() => {{ const key = Symbol.for('sp-css'); \
         const sheet = document[key] ??= new CSSStyleSheet(); \
         sheet.replaceSync({css}); \
         const others = document.adoptedStyleSheets.filter((s) => s !== sheet); \
         document.adoptedStyleSheets = [...others, sheet]; }})()"
    )
}

#[cfg(test)]
mod tests {
    use super::script;

    #[test]
    fn the_css_is_one_string_of_the_script_whatever_it_holds() {
        let css = "a { content: \"\\\"; }\n/* `${x}` ' */";
        let script = script(css);
        let json = serde_json::to_string(css).unwrap();
        assert!(script.contains(&format!("sheet.replaceSync({json});")));
        assert!(!script.contains('\n'));
    }
}
