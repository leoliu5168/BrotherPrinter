//! The layout engine leaves out hidden sheets, but prints hidden rows and columns: everything a
//! filter took away, and the column with the purchase prices.

fn attribute<'a>(tag: &'a str, name: &str) -> Option<(usize, &'a str, usize)> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)?;
    let value = &tag[at + key.len()..];
    let len = value.find('"')?;
    Some((at, &value[..len], at + key.len() + len + 1))
}

/// Hidden columns get no width; hidden rows lose their cells and nearly all of their height (0
/// means "default" to the engine). Row numbers stay, so that merged cells and pictures keep
/// their places.
pub fn without_hidden(xml: &str) -> String {
    rewrite(&rewrite(xml, "<col "), "<row ")
}

fn rewrite(xml: &str, start: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(at) = rest.find(start) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find('>') else { break };
        let (tag, after) = rest.split_at(end + 1);
        rest = after;
        if !attribute(tag, "hidden").is_some_and(|(_, v, _)| matches!(v, "1" | "true")) {
            out.push_str(tag);
            continue;
        }
        let empty = tag.ends_with("/>");
        let mut head = tag.trim_end_matches('>').trim_end_matches('/').trim_end().to_string();
        for name in ["ht", "customHeight", "width", "customWidth"] {
            if let Some((from, _, to)) = attribute(&head, name) {
                head.replace_range(from..to, "");
            }
        }
        out.push_str(&head);
        if start == "<col " {
            out.push_str(" width=\"0\" customWidth=\"1\"");
            out.push_str(if empty { "/>" } else { ">" });
            continue;
        }
        out.push_str(" ht=\"0.01\" customHeight=\"1\"/>");
        if !empty {
            rest = rest.split_once("</row>").map_or("", |(_, r)| r);
        }
    }
    out.push_str(rest);
    out
}
