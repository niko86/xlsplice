//! Reading data validations: from the sheets a caller named to the rules
//! each sheet's part declares on what its cells accept.
//!
//! A sheet keeps them in two places. The plain ones sit in
//! `<dataValidations>` after the sheet data. The ones Excel 2010 writes, which
//! is where a list drawn from another sheet goes, sit in an extension at the
//! end of the part, under another namespace, with their formulas and ranges
//! in child elements rather than attributes. Both are answered, the same
//! facts in the same fields, as the part spells them: nothing here parses a
//! range or a formula, or works out what a list offers.

use std::io::{Read, Seek};

use roxmltree::{Document, Node};

use crate::error::{Error, Result};
use crate::package::Package;
use crate::relationships::Relationships;
use crate::target::resolve_sheet;
use crate::walk::{self, OfEnvelope};
use crate::workbook::Workbook;
use crate::worksheet;
use crate::xml::{children, text_of};

/// The namespace of Excel 2010's worksheet extensions, the `x14` prefix.
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";

/// The namespace an extension's formulas and ranges are written in, the
/// `xm` prefix.
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";

/// Which of the two places in the part a validation was declared in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `<dataValidations>`, after the sheet data.
    Plain,
    /// `<x14:dataValidations>`, in the extension list.
    X14,
}

impl Source {
    /// How the JSON contract and the rows spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Plain => "plain",
            Source::X14 => "x14",
        }
    }
}

/// One data validation, as the part spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// The `type` attribute, or `none`, the schema's default, where the part
    /// spells none.
    pub kind: String,
    /// The `operator` attribute, or nothing where the part spells none.
    pub operator: Option<String>,
    /// The first formula's text, or nothing where there is none.
    pub formula1: Option<String>,
    /// The second formula's text, or nothing where there is none.
    pub formula2: Option<String>,
    /// The areas the validation covers, each as spelled, in the order
    /// spelled.
    pub ranges: Vec<String>,
    /// Whether a blank cell passes.
    pub allow_blank: bool,
    /// Where the part declared it.
    pub source: Source,
}

/// One sheet a `validations` operand named, and the validations its part
/// declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationsReport {
    /// The sheet, in the package's own spelling.
    pub sheet: String,
    /// The plain validations in part order, then the x14 ones.
    pub validations: Vec<Validation>,
}

/// Read the data validations of each sheet `sheets` names, in the order the
/// sheets were named.
///
/// Every sheet is resolved before any part is read, as `cells` and `merged`
/// resolve them, so a sheet the package lacks, or one that is not a
/// worksheet, fails the read before a part is opened. A sheet named twice is
/// answered twice; its part is parsed once.
pub fn read<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    sheets: &[String],
) -> Result<Vec<ValidationsReport>> {
    let rels = Relationships::read(package, workbook.part())?;
    let resolved: Vec<(String, String)> = sheets
        .iter()
        .map(|sheet| resolve_sheet(package, &rels, workbook, sheet))
        .collect::<Result<_>>()?;

    let mut parts: Vec<(String, OfEnvelope<_>)> = Vec::new();
    for (sheet, part) in &resolved {
        if !parts.iter().any(|(read, _)| read == part) {
            let reading = OfEnvelope(move |document: &Document| declared(document, sheet));
            parts.push((part.clone(), reading));
        }
    }
    let names: Vec<String> = parts.iter().map(|(part, _)| part.clone()).collect();
    let held: Vec<(String, Vec<Validation>)> =
        names.into_iter().zip(walk::read(package, parts)?).collect();

    Ok(resolved
        .into_iter()
        .map(|(sheet, part)| ValidationsReport {
            validations: held
                .iter()
                .find(|(read, _)| *read == part)
                .map(|(_, validations)| validations.clone())
                .unwrap_or_default(),
            sheet,
        })
        .collect())
}

/// The validations a worksheet part declares, the plain ones in part order
/// and then the x14 ones, for the sheet called `sheet`, which is named only
/// so that a failure can say which sheet it was.
///
/// One walk over the root's children. The main namespace's elements are
/// known by local name alone, as every reader here knows them; an
/// extension's are known by namespace too, because an extension list may
/// hold any vendor's elements and only the namespace says whose they are.
pub(crate) fn declared(document: &Document, sheet: &str) -> Result<Vec<Validation>> {
    let (mut plain, mut x14) = (Vec::new(), Vec::new());
    for child in worksheet::worksheet_root(document)?.children() {
        match child.tag_name().name() {
            "dataValidations" if child.is_element() => {
                for node in children(child, "dataValidation") {
                    plain.push(validation(node, sheet, Source::Plain)?);
                }
            }
            "extLst" if child.is_element() => {
                for list in
                    children(child, "ext").flat_map(|ext| within(ext, X14, "dataValidations"))
                {
                    for node in within(list, X14, "dataValidation") {
                        x14.push(validation(node, sheet, Source::X14)?);
                    }
                }
            }
            _ => {}
        }
    }
    plain.extend(x14);
    Ok(plain)
}

/// One validation element of either form. The attributes are the same in
/// both; the formulas and the ranges are not where the plain form keeps
/// them in the x14 one.
fn validation(node: Node, sheet: &str, source: Source) -> Result<Validation> {
    let (formula1, formula2, sqref) = match source {
        Source::Plain => (
            children(node, "formula1").next().map(text_of),
            children(node, "formula2").next().map(text_of),
            node.attribute("sqref").map(str::to_owned),
        ),
        Source::X14 => (
            x14_formula(node, "formula1"),
            x14_formula(node, "formula2"),
            within(node, XM, "sqref").next().map(text_of),
        ),
    };
    let sqref = sqref.ok_or_else(|| {
        Error::unreadable(format!(
            "sheet '{sheet}' declares a data validation ({}) naming no cells",
            source.as_str()
        ))
    })?;
    Ok(Validation {
        kind: node.attribute("type").unwrap_or("none").to_owned(),
        operator: node.attribute("operator").map(str::to_owned),
        formula1,
        formula2,
        ranges: sqref.split_whitespace().map(str::to_owned).collect(),
        allow_blank: matches!(node.attribute("allowBlank"), Some("1" | "true")),
        source,
    })
}

/// The text of an x14 formula, which is held in an `<xm:f>` inside the
/// `<x14:formula1>` or `<x14:formula2>`, or nothing where either is absent.
fn x14_formula(node: Node, name: &'static str) -> Option<String> {
    within(node, X14, name)
        .next()
        .and_then(|formula| within(formula, XM, "f").next())
        .map(text_of)
}

/// The direct children of `parent` that are elements called `name` in the
/// namespace `uri`, whatever prefix the part binds it to.
fn within<'a, 'input>(
    parent: Node<'a, 'input>,
    uri: &'static str,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    children(parent, name).filter(move |node| node.tag_name().namespace() == Some(uri))
}
