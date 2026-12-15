//! Complexity limits for untrusted SVG, checked on the XML before usvg expands `<use>`.
use anyhow::{bail, ensure};
use roxmltree::{Document, Node, NodeId, ParsingOptions};
use std::collections::HashMap;

const MAX_DEPTH: usize = 64;
const MAX_FILTER_PRIMITIVES: usize = 64;
const MAX_RESOURCE_ELEMENTS: usize = 256;
const MAX_STD_DEVIATION: f64 = 100.0;

#[derive(Debug, Clone, Copy)]
pub struct SvgLimits {
    /// Cap on elements after every `<use>` is expanded.
    pub max_elements: usize,
    /// Cap on `<use>` references before expansion.
    pub max_uses: usize,
    pub allow_dtd: bool,
}

/// Strict limits for SVG received from collaboration peers.
pub const SYNC_LIMITS: SvgLimits = SvgLimits {
    max_elements: 20_000,
    max_uses: 1_000,
    allow_dtd: false,
};

/// Looser limits for any SVG about to be rasterized, which may be a large local import.
pub const RENDER_LIMITS: SvgLimits = SvgLimits {
    max_elements: 200_000,
    max_uses: 10_000,
    allow_dtd: true,
};

/// Rejects SVG whose element count, nesting, `<use>` expansion, filters or blur radii could
/// exhaust CPU or memory when parsed and rendered.
pub fn check_svg_limits(svg: &str, limits: SvgLimits) -> anyhow::Result<()> {
    let doc = Document::parse_with_options(
        svg,
        ParsingOptions {
            allow_dtd: limits.allow_dtd,
            nodes_limit: u32::try_from(limits.max_elements.saturating_mul(8)).unwrap_or(u32::MAX),
            ..Default::default()
        },
    )?;
    let (mut uses, mut primitives, mut resources) = (0, 0, 0);
    let mut ids = HashMap::new();
    for node in doc.descendants().filter(Node::is_element) {
        ensure!(
            node.ancestors().count() <= MAX_DEPTH,
            "svg nested too deeply"
        );
        let name = node.tag_name().name();
        match name {
            "use" => uses += 1,
            "filter" | "pattern" | "mask" | "clipPath" => resources += 1,
            n if n.starts_with("fe") => primitives += 1,
            _ => {}
        }
        if let Some(id) = node.attribute("id") {
            ids.entry(id).or_insert(node.id());
        }
        if let Some(dev) = node.attribute("stdDeviation") {
            let blur_ok = dev.split([' ', ',']).filter(|v| !v.is_empty()).all(|v| {
                v.parse::<f64>()
                    .is_ok_and(|v| (0.0..=MAX_STD_DEVIATION).contains(&v))
            });
            ensure!(blur_ok, "blur radius out of range");
        }
    }
    ensure!(
        uses <= limits.max_uses,
        "too many <use> elements ({uses} > {})",
        limits.max_uses
    );
    ensure!(
        primitives <= MAX_FILTER_PRIMITIVES,
        "too many filter primitives"
    );
    ensure!(
        resources <= MAX_RESOURCE_ELEMENTS,
        "too many filters, patterns or masks"
    );

    let mut memo = HashMap::new();
    let total = expanded_size(
        &doc,
        doc.root_element(),
        &ids,
        &mut memo,
        limits.max_elements,
    )?;
    ensure!(total <= limits.max_elements, "svg too complex");
    Ok(())
}

/// Element count of `node` with every `<use>` replaced by what it references.
fn expanded_size(
    doc: &Document,
    node: Node,
    ids: &HashMap<&str, NodeId>,
    memo: &mut HashMap<NodeId, Option<usize>>,
    max: usize,
) -> anyhow::Result<usize> {
    match memo.get(&node.id()) {
        Some(Some(size)) => return Ok(*size),
        Some(None) => bail!("cyclic <use> reference"),
        None => {}
    }
    memo.insert(node.id(), None);
    let mut size = 1usize;
    for child in node.children().filter(Node::is_element) {
        size = size.saturating_add(expanded_size(doc, child, ids, memo, max)?);
    }
    if node.tag_name().name() == "use"
        && let Some(target) = node
            .attributes()
            .find(|a| a.name() == "href")
            .and_then(|a| a.value().strip_prefix('#'))
            .and_then(|id| ids.get(id))
    {
        size = size.saturating_add(expanded_size(
            doc,
            doc.get_node(*target).unwrap(),
            ids,
            memo,
            max,
        )?);
    }
    ensure!(size <= max, "svg too complex");
    memo.insert(node.id(), Some(size));
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</svg>"##
        )
    }

    #[test]
    fn accepts_ordinary_svg() {
        let s = svg(
            r##"<defs><g id="a"><rect/></g></defs><use href="#a"/><filter id="f"><feGaussianBlur stdDeviation="2 3"/></filter>"##,
        );
        assert!(check_svg_limits(&s, SYNC_LIMITS).is_ok());
    }

    #[test]
    fn render_limit_allows_text_heavy_use_with_bounded_expansion() {
        let body = format!(
            r##"<defs><path id="glyph" d="M0 0h1v1z"/></defs>{}"##,
            r##"<use href="#glyph"/>"##.repeat(1_500)
        );
        let svg = svg(&body);
        assert!(check_svg_limits(&svg, SYNC_LIMITS).is_err());
        assert!(check_svg_limits(&svg, RENDER_LIMITS).is_ok());
    }

    #[test]
    fn rejects_exponential_use_chain() {
        let mut body = String::from(r##"<g id="g0"><rect/><rect/></g>"##);
        for i in 1..30 {
            body += &format!(
                r##"<g id="g{i}"><use href="#g{}"/><use xlink:href="#g{}"/></g>"##,
                i - 1,
                i - 1
            );
        }
        assert!(check_svg_limits(&svg(&body), RENDER_LIMITS).is_err());
    }

    #[test]
    fn rejects_cycles_depth_blur_and_primitive_floods() {
        assert!(
            check_svg_limits(&svg(r##"<g id="a"><use href="#a"/></g>"##), RENDER_LIMITS).is_err()
        );
        let deep = "<g>".repeat(100) + &"</g>".repeat(100);
        assert!(check_svg_limits(&svg(&deep), RENDER_LIMITS).is_err());
        let blur = r#"<filter><feGaussianBlur stdDeviation="100000"/></filter>"#;
        assert!(check_svg_limits(&svg(blur), RENDER_LIMITS).is_err());
        let flood = "<filter>".to_string() + &"<feFlood/>".repeat(100) + "</filter>";
        assert!(check_svg_limits(&svg(&flood), RENDER_LIMITS).is_err());
        let many = "<rect/>".repeat(30_000);
        assert!(check_svg_limits(&svg(&many), SYNC_LIMITS).is_err());
        assert!(check_svg_limits(&svg(&many), RENDER_LIMITS).is_ok());
    }
}
