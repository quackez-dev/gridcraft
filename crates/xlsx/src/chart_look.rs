//! CraftTools GC-U3: a chart's own formatting, read from its chart part so it is drawn as the
//! spreadsheet application that made it draws it: the chart area's fill, the text size, weight and
//! colour of the title, legend, axis labels and data labels, what data labels show, gridline and
//! axis line colours, a manual layout of the plot area and legend, and pie slice colours.
//!
//! Colours are resolved against the workbook theme when the file is read (scheme colours with
//! their `lumMod`, `lumOff`, `tint`, `shade`, `alpha`… transforms), into 0xAARRGGBB. A gradient
//! keeps its first and last stops; a slice's gradient gives the stop nearest its middle.

use craft_drawingml::color::{Rgba as DmlRgba, SchemeSlot, apply, preset};
use craft_drawingml::style::{ColorBase, ColorRef};
use gridcraft_model::{ChartFill, ChartLook, ChartText, LabelShow};

use crate::chart::to_craft_el;
use crate::xml::El;

/// The most slice colours kept.
const MAX_POINTS: usize = 1_000;
/// The most gradient stops read.
const MAX_STOPS: usize = 16;
const COLOR_TAGS: [&str; 6] = ["srgbClr", "schemeClr", "sysClr", "prstClr", "scrgbClr", "hslClr"];

/// The theme colour index of a scheme slot (lt1, dk1, lt2, dk2, accent1..6, hlink, folHlink).
fn slot_index(slot: &SchemeSlot) -> Option<usize> {
    Some(match slot {
        SchemeSlot::Bg1 | SchemeSlot::Lt1 => 0,
        SchemeSlot::Tx1 | SchemeSlot::Dk1 => 1,
        SchemeSlot::Bg2 | SchemeSlot::Lt2 => 2,
        SchemeSlot::Tx2 | SchemeSlot::Dk2 => 3,
        SchemeSlot::Accent1 => 4,
        SchemeSlot::Accent2 => 5,
        SchemeSlot::Accent3 => 6,
        SchemeSlot::Accent4 => 7,
        SchemeSlot::Accent5 => 8,
        SchemeSlot::Accent6 => 9,
        SchemeSlot::Hlink => 10,
        SchemeSlot::FolHlink => 11,
        SchemeSlot::PhClr => return None,
    })
}

/// A colour reference resolved against the theme colours (0xRRGGBB each), as 0xAARRGGBB.
fn argb(c: &ColorRef, theme: &[u32; 12]) -> Option<u32> {
    let base = match &c.base {
        ColorBase::Rgb { rgb } => *rgb,
        ColorBase::Scheme { slot } => {
            let v = *theme.get(slot_index(slot)?)?;
            DmlRgba { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8, a: 0xFF }
        }
        ColorBase::System { last, .. } => *last,
        ColorBase::Preset { name } => preset(name)?,
    };
    let c = apply(base, &c.mods);
    Some((u32::from(c.a) << 24) | (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b))
}

/// The first colour element in `container` (`solidFill`, `gs`), resolved.
fn color_in(container: &El, theme: &[u32; 12]) -> Option<u32> {
    let c = container.children.iter().find(|k| COLOR_TAGS.contains(&k.name.as_str()))?;
    let c = craft_drawingml::read::color_el(&to_craft_el(c))?;
    argb(&c, theme)
}

/// A gradient's stops by position (0..100000), colours resolved.
fn stops(g: &El, theme: &[u32; 12]) -> Vec<(f64, u32)> {
    let mut v: Vec<(f64, u32)> = g
        .child("gsLst")
        .map(|l| {
            l.kids("gs")
                .take(MAX_STOPS)
                .filter_map(|gs| {
                    let pos = gs.attr("pos").and_then(|p| p.trim().parse::<f64>().ok()).filter(|p| p.is_finite()).unwrap_or(0.0);
                    Some((pos, color_in(gs, theme)?))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

/// The fill of a shape's properties (`c:spPr`).
fn fill(sp_pr: &El, theme: &[u32; 12]) -> Option<ChartFill> {
    if sp_pr.child("noFill").is_some() {
        return Some(ChartFill::None);
    }
    if let Some(s) = sp_pr.child("solidFill") {
        return color_in(s, theme).map(|color| ChartFill::Solid { color });
    }
    let g = sp_pr.child("gradFill")?;
    let st = stops(g, theme);
    let (first, last) = (st.first()?.1, st.last()?.1);
    if g.child("path").is_some() {
        // A path gradient starts at its centre (`fillToRect`) and ends at the border.
        return Some(ChartFill::Radial { center: first, edge: last });
    }
    let angle = g.child("lin").and_then(|l| l.attr("ang")).and_then(|a| a.trim().parse::<f64>().ok()).filter(|a| a.is_finite()).map_or(90.0, |a| a / 60_000.0);
    Some(ChartFill::Linear { from: first, to: last, angle: angle.rem_euclid(360.0) as f32 })
}

/// One colour for a shape's fill: a solid fill's, or a gradient's stop nearest its middle.
fn main_color(sp_pr: &El, theme: &[u32; 12]) -> Option<u32> {
    if let Some(s) = sp_pr.child("solidFill") {
        return color_in(s, theme);
    }
    let st = stops(sp_pr.child("gradFill")?, theme);
    st.iter().min_by(|a, b| (a.0 - 50_000.0).abs().total_cmp(&(b.0 - 50_000.0).abs())).map(|s| s.1)
}

/// A line's colour (`c:spPr/a:ln`): transparent when it has no fill.
fn line_color(sp_pr: &El, theme: &[u32; 12]) -> Option<u32> {
    let ln = sp_pr.child("ln")?;
    if ln.child("noFill").is_some() {
        return Some(0);
    }
    ln.child("solidFill").and_then(|f| color_in(f, theme))
}

/// The default text of an element: its `c:txPr`, else its rich text (`c:tx/c:rich`), with a run's
/// own properties over the paragraph's defaults.
fn text(el: &El, theme: &[u32; 12]) -> Option<ChartText> {
    let para = el.path(&["txPr", "p"]).or_else(|| el.path(&["tx", "rich", "p"]))?;
    let def = para.path(&["pPr", "defRPr"]);
    let run = para.path(&["r", "rPr"]);
    let attr = |k: &str| run.and_then(|r| r.attr(k)).or_else(|| def.and_then(|d| d.attr(k)));
    let size = attr("sz").and_then(|s| s.trim().parse::<f32>().ok()).map(|s| s / 100.0).filter(|s| (1.0..=400.0).contains(s));
    let bold = attr("b").map(|b| matches!(b.trim(), "1" | "true"));
    let color = run.and_then(|r| r.child("solidFill")).or_else(|| def.and_then(|d| d.child("solidFill"))).and_then(|f| color_in(f, theme));
    (size.is_some() || bold.is_some() || color.is_some()).then_some(ChartText { size, bold, color })
}

/// What a `c:dLbls` element shows.
fn label_show(d: &El) -> LabelShow {
    let on = |k: &str| d.child(k).is_some_and(|c| c.flag("val", true));
    LabelShow { value: on("showVal"), percent: on("showPercent"), category: on("showCatName"), series: on("showSerName") }
}

/// A manual layout (`c:layout/c:manualLayout`) in edge mode, as fractions of the chart.
fn layout(el: &El) -> Option<[f32; 4]> {
    let m = el.path(&["layout", "manualLayout"])?;
    let edge = |k: &str| m.child_val(k).is_some_and(|v| v == "edge");
    if !(edge("xMode") && edge("yMode")) {
        return None;
    }
    let num = |k: &str| m.child_val(k).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite());
    let (x, y, w, h) = (num("x")?.clamp(0.0, 1.0), num("y")?.clamp(0.0, 1.0), num("w")?.clamp(0.0, 1.0), num("h")?.clamp(0.0, 1.0));
    (w > 0.0 && h > 0.0).then_some([x, y, w.min(1.0 - x), h.min(1.0 - y)])
}

/// A chart part's formatting (`root`: its `c:chartSpace`), colours against `theme`.
pub(crate) fn read_look(root: &El, theme: &[u32; 12]) -> ChartLook {
    let mut look = ChartLook { area: root.child("spPr").and_then(|s| fill(s, theme)), ..ChartLook::default() };
    let Some(chart) = root.child("chart") else { return look };
    look.title = chart.child("title").and_then(|t| text(t, theme));
    if let Some(legend) = chart.child("legend") {
        look.legend = text(legend, theme);
        look.legend_layout = layout(legend);
    }
    let Some(plot) = chart.child("plotArea") else { return look };
    look.plot_layout = layout(plot);
    let groups: Vec<&El> = plot.children.iter().filter(|g| g.name.ends_with("Chart")).collect();
    let first_ser = groups.iter().find_map(|g| g.child("ser"));
    // Data labels: the first series' own, else its group's.
    let group_labels = groups.iter().find_map(|g| g.child("dLbls"));
    let ser_labels = first_ser.and_then(|s| s.child("dLbls"));
    if let Some(d) = ser_labels.or(group_labels) {
        let show = label_show(d);
        look.label_show = Some(show);
        look.labels = text(d, theme).or_else(|| group_labels.and_then(|g| text(g, theme)));
    }
    // Axis labels and lines: the first axis that gives them.
    let axes: Vec<&El> = plot.children.iter().filter(|a| matches!(a.name.as_str(), "catAx" | "valAx" | "dateAx" | "serAx")).collect();
    look.axis = axes.iter().find_map(|a| text(a, theme));
    look.axis_line = axes.iter().filter_map(|a| a.child("spPr")).find_map(|s| line_color(s, theme));
    look.gridline = axes.iter().filter_map(|a| a.path(&["majorGridlines", "spPr"])).find_map(|s| line_color(s, theme));
    // Slice colours of a pie or doughnut (`c:dPt` of its first series).
    if groups.iter().any(|g| matches!(g.name.as_str(), "pieChart" | "pie3DChart" | "doughnutChart" | "ofPieChart"))
        && let Some(ser) = first_ser
    {
        for dp in ser.kids("dPt").take(MAX_POINTS) {
            let (Some(i), Some(c)) = (dp.child_val("idx").and_then(|v| v.trim().parse::<usize>().ok()), dp.child("spPr").and_then(|s| main_color(s, theme)))
            else {
                continue;
            };
            if i < MAX_POINTS {
                if look.point_colors.len() <= i {
                    look.point_colors.resize(i + 1, 0);
                }
                if let Some(slot) = look.point_colors.get_mut(i) {
                    *slot = c;
                }
            }
        }
    }
    look
}


#[cfg(test)]
mod tests {
    use super::*;

    /// lt1, dk1, lt2, dk2, accent1..6, hlink, folHlink.
    const THEME: [u32; 12] = [0xFFFFFF, 0x000000, 0xE8E8E8, 0x0E2841, 0x156082, 0xE97132, 0x196B24, 0x0F9ED5, 0xA02B93, 0x4EA72E, 0x467886, 0x96607D];

    /// A pie chart formatted as a spreadsheet application saves one: a radial grey gradient
    /// behind it, light bold title, a legend with its own box, percentage labels in white, and
    /// slices with gradient fills (one with a darker accent).
    const PIE: &str = r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:title><c:tx><c:rich><a:p><a:pPr><a:defRPr sz="1600" b="1"><a:solidFill><a:schemeClr val="lt1"><a:lumMod val="95000"/></a:schemeClr></a:solidFill></a:defRPr></a:pPr><a:r><a:rPr lang="en-US"/><a:t>Spending</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:layout><c:manualLayout><c:layoutTarget val="inner"/><c:xMode val="edge"/><c:yMode val="edge"/><c:x val="0.05"/><c:y val="0.05"/><c:w val="0.9"/><c:h val="0.4"/></c:manualLayout></c:layout><c:pieChart><c:varyColors val="1"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dPt><c:idx val="0"/><c:spPr><a:gradFill><a:gsLst><a:gs pos="0"><a:schemeClr val="accent1"><a:tint val="94000"/></a:schemeClr></a:gs><a:gs pos="50000"><a:schemeClr val="accent1"/></a:gs><a:gs pos="100000"><a:schemeClr val="accent1"><a:shade val="78000"/></a:schemeClr></a:gs></a:gsLst><a:lin ang="5400000"/></a:gradFill></c:spPr></c:dPt><c:dPt><c:idx val="6"/><c:spPr><a:solidFill><a:schemeClr val="accent1"><a:lumMod val="60000"/></a:schemeClr></a:solidFill></c:spPr></c:dPt><c:dLbls><c:txPr><a:p><a:pPr><a:defRPr sz="1400"><a:solidFill><a:schemeClr val="bg1"/></a:solidFill></a:defRPr></a:pPr></a:p></c:txPr><c:showVal val="0"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="1"/></c:dLbls></c:ser></c:pieChart></c:plotArea><c:legend><c:legendPos val="r"/><c:layout><c:manualLayout><c:xMode val="edge"/><c:yMode val="edge"/><c:x val="0.05"/><c:y val="0.45"/><c:w val="0.5"/><c:h val="0.5"/></c:manualLayout></c:layout><c:txPr><a:p><a:pPr><a:defRPr sz="1800"><a:solidFill><a:schemeClr val="lt1"><a:lumMod val="85000"/></a:schemeClr></a:solidFill></a:defRPr></a:pPr></a:p></c:txPr></c:legend></c:chart><c:spPr><a:gradFill><a:gsLst><a:gs pos="0"><a:schemeClr val="dk1"><a:lumMod val="65000"/><a:lumOff val="35000"/></a:schemeClr></a:gs><a:gs pos="100000"><a:schemeClr val="dk1"><a:lumMod val="85000"/><a:lumOff val="15000"/></a:schemeClr></a:gs></a:gsLst><a:path path="circle"><a:fillToRect l="50000" t="50000" r="50000" b="50000"/></a:path></a:gradFill></c:spPr></c:chartSpace>"#;

    fn grey(c: u32) -> u8 {
        let (r, g, b) = ((c >> 16) as u8, (c >> 8) as u8, c as u8);
        assert!(r == g && g == b, "{c:08X} is a grey");
        r
    }

    #[test]
    fn an_excel_pie_reads_its_fill_text_labels_layout_and_slice_colours() {
        let look = read_look(&crate::xml::parse(PIE.as_bytes()).unwrap(), &THEME);
        // The background: a radial gradient, lighter in the middle than at the border.
        let Some(ChartFill::Radial { center, edge }) = look.area else { panic!("{:?}", look.area) };
        assert!(grey(center) > grey(edge), "{center:08X} {edge:08X}");
        // The title: 16 pt, bold, near white.
        let title = look.title.unwrap();
        assert_eq!((title.size, title.bold), (Some(16.0), Some(true)));
        assert!(grey(title.color.unwrap()) > 200);
        // The labels show percentages only, in white at 14 pt.
        let show = look.label_show.unwrap();
        assert!(show.percent && !show.value && !show.category);
        let labels = look.labels.unwrap();
        assert_eq!((labels.size, labels.color), (Some(14.0), Some(0xFFFF_FFFF)));
        // The legend: 18 pt, in its own box; the plot area has its own box too.
        assert_eq!(look.legend.unwrap().size, Some(18.0));
        assert_eq!(look.legend_layout, Some([0.05, 0.45, 0.5, 0.5]));
        assert_eq!(look.plot_layout, Some([0.05, 0.05, 0.9, 0.4]));
        // Slice colours: the gradient's middle stop, and a darker accent for the seventh slice.
        assert_eq!(look.point_colors.len(), 7);
        assert_eq!(look.point_colors[0] & 0xFF_FFFF, 0x156082);
        assert_eq!(look.point_colors[1], 0, "a slice the file doesn't colour");
        let dark = look.point_colors[6];
        assert!(dark != 0 && (dark & 0xFF) < 0x82, "darker than accent1: {dark:08X}");
    }

    #[test]
    fn a_chart_without_formatting_reads_an_empty_look() {
        let xml = r#"<c:chartSpace xmlns:c="c"><c:chart><c:plotArea><c:barChart><c:ser><c:idx val="0"/></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
        assert!(read_look(&crate::xml::parse(xml.as_bytes()).unwrap(), &THEME).is_empty());
    }
}
