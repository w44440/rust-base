//! 工作簿候选拆分。
//!
//! 这里故意不把 Excel 解析细节泄漏到模板领域：一个上传工作簿先经过本模块，
//! 再由上层为每个有效 Sheet 创建候选。拆分时保留原压缩包中的 XML、样式、
//! 图片和关系文件，只把 workbook.xml 的 Sheet 清单收窄到目标 Sheet，因此
//! 不会经历“读出来再写回”导致的格式丢失。

use std::io::{Cursor, Read, Write};

use anyhow::{Context, bail};
use quick_xml::events::Event;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbookSheet {
    pub name: String,
    pub ordinal: i32,
    pub path: String,
    pub visible: bool,
    pub has_content: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbookInfo {
    pub sheets: Vec<WorkbookSheet>,
}

/// 只读提取目标 Sheet 的单元格值和样式编号，供候选预览使用。
pub fn preview_sheet(
    bytes: &[u8],
    target: &WorkbookSheet,
) -> anyhow::Result<Vec<crate::repo::CandidateCell>> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).context("读取 xlsx 压缩包失败")?;
    let xml = read_entry(&mut archive, &target.path)?;
    let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let mut cells = Vec::new();
    let mut current: Option<(String, Option<String>)> = None;
    let mut in_value = false;
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) if e.name().as_ref() == b"c" => {
                current = Some((
                    attr(e.attributes(), b"r").unwrap_or_default(),
                    attr(e.attributes(), b"s"),
                ));
            }
            Event::Start(e) if e.name().as_ref() == b"v" || e.name().as_ref() == b"t" => {
                in_value = true;
            }
            Event::Text(e) if in_value => {
                if let Some((reference, style_id)) = current.as_ref() {
                    cells.push(crate::repo::CandidateCell {
                        reference: reference.clone(),
                        value: e.unescape()?.into_owned(),
                        style_id: style_id.clone(),
                    });
                }
            }
            Event::End(e) if e.name().as_ref() == b"v" || e.name().as_ref() == b"t" => {
                in_value = false;
            }
            Event::End(e) if e.name().as_ref() == b"c" => current = None,
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(cells)
}

pub const MAX_XLSX_BYTES: usize = 20 * 1024 * 1024;

fn attr<'a>(attrs: quick_xml::events::attributes::Attributes<'a>, key: &[u8]) -> Option<String> {
    attrs.filter_map(Result::ok).find_map(|a| {
        (a.key.as_ref() == key).then(|| String::from_utf8_lossy(a.value.as_ref()).into_owned())
    })
}

fn relationship_target(rels: &[u8], id: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_reader(rels);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf).ok()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"Relationship" => {
                if attr(e.attributes(), b"Id").as_deref() == Some(id) {
                    let target = attr(e.attributes(), b"Target")?;
                    return Some(if target.starts_with('/') {
                        target.trim_start_matches('/').to_string()
                    } else {
                        format!("xl/{target}")
                    });
                }
            }
            Event::Eof => return None,
            _ => {}
        }
        buf.clear();
    }
}

fn sheet_has_content(xml: &[u8]) -> bool {
    // <c> with a value/formula, inline text, a drawing, or a legacy object is
    // actual content. A cell containing only a style is intentionally ignored.
    let text = String::from_utf8_lossy(xml);
    text.contains("<v>")
        || text.contains("<f")
        || text.contains("<is>")
        || text.contains("<drawing")
        || text.contains("<oleObject")
        || text.contains("<legacyDrawing")
}

/// 读取工作簿的可见 Sheet，并按 Excel 的显示顺序编号。
pub fn inspect_xlsx(bytes: &[u8]) -> anyhow::Result<WorkbookInfo> {
    anyhow::ensure!(bytes.len() <= MAX_XLSX_BYTES, "模板文件不能超过 20 MB");
    anyhow::ensure!(bytes.starts_with(b"PK"), "不是有效的 xlsx 压缩包");
    let mut archive = ZipArchive::new(Cursor::new(bytes)).context("读取 xlsx 压缩包失败")?;
    let workbook = read_entry(&mut archive, "xl/workbook.xml")?;
    let rels = read_entry(&mut archive, "xl/_rels/workbook.xml.rels")?;
    let mut reader = quick_xml::Reader::from_reader(workbook.as_slice());
    let mut buf = Vec::new();
    let mut sheets = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .context("读取 workbook.xml 失败")?
        {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"sheet" => {
                let name = attr(e.attributes(), b"name").unwrap_or_default();
                let state = attr(e.attributes(), b"state");
                let rid = attr(e.attributes(), b"r:id").unwrap_or_default();
                let path = relationship_target(&rels, &rid)
                    .ok_or_else(|| anyhow::anyhow!("Sheet {name:?} 缺少关系"))?;
                let sheet_xml = read_entry(&mut archive, &path)?;
                let visible = !matches!(state.as_deref(), Some("hidden" | "veryHidden"));
                if visible {
                    sheets.push(WorkbookSheet {
                        ordinal: sheets.len() as i32,
                        name,
                        path,
                        visible,
                        has_content: sheet_has_content(&sheet_xml),
                    });
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(WorkbookInfo { sheets })
}

fn read_entry<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> anyhow::Result<Vec<u8>> {
    let mut file = archive
        .by_name(name)
        .with_context(|| format!("xlsx 缺少 {name}"))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .with_context(|| format!("读取 {name} 失败"))?;
    Ok(bytes)
}

/// 产生只包含目标 Sheet 的 xlsx。除 workbook.xml 的 Sheet 清单外，所有
/// 原始条目原样复制，故目标 Sheet 的内容、样式、共享字符串、图片和关系均保留。
pub fn split_xlsx(bytes: &[u8], target: &WorkbookSheet) -> anyhow::Result<Vec<u8>> {
    let mut input = ZipArchive::new(Cursor::new(bytes)).context("读取 xlsx 压缩包失败")?;
    let workbook = read_entry(&mut input, "xl/workbook.xml")?;
    let filtered = filter_workbook_sheets(&workbook, &target.name)?;
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut entry = input.by_index(index).context("读取 xlsx 条目失败")?;
        let name = entry.name().to_string();
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        if name == "xl/workbook.xml" {
            data = filtered.clone();
        }
        let options = SimpleFileOptions::default().compression_method(entry.compression());
        output.start_file(name, options)?;
        output.write_all(&data)?;
    }
    Ok(output.finish()?.into_inner())
}

fn filter_workbook_sheets(xml: &[u8], wanted: &str) -> anyhow::Result<Vec<u8>> {
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut writer = quick_xml::Writer::new(Vec::new());
    let mut buf = Vec::new();
    let mut in_sheets = false;
    let mut skipping_sheet = false;
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) if e.name().as_ref() == b"sheets" => {
                in_sheets = true;
                writer.write_event(Event::Start(e))?;
            }
            Event::End(e) if e.name().as_ref() == b"sheets" => {
                in_sheets = false;
                writer.write_event(Event::End(e))?;
            }
            Event::Start(e) if in_sheets && e.name().as_ref() == b"sheet" => {
                if attr(e.attributes(), b"name").as_deref() == Some(wanted) {
                    writer.write_event(Event::Start(e))?;
                } else {
                    skipping_sheet = true;
                }
            }
            Event::Empty(e) if in_sheets && e.name().as_ref() == b"sheet" => {
                if attr(e.attributes(), b"name").as_deref() == Some(wanted) {
                    writer.write_event(Event::Empty(e))?;
                }
            }
            Event::End(e) if in_sheets && e.name().as_ref() == b"sheet" => {
                if skipping_sheet {
                    skipping_sheet = false;
                } else {
                    writer.write_event(Event::End(e))?;
                }
            }
            Event::Eof => break,
            event => writer.write_event(event)?,
        }
        buf.clear();
    }
    let result = writer.into_inner();
    if !String::from_utf8_lossy(&result).contains("name=\"") {
        bail!("目标 Sheet 不存在：{wanted}");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_without_values_are_blank() {
        assert!(!sheet_has_content(
            b"<worksheet><sheetData><c r=\"A1\" s=\"2\"/></sheetData></worksheet>"
        ));
        assert!(sheet_has_content(
            b"<worksheet><sheetData><c r=\"A1\"><v>1</v></c></sheetData></worksheet>"
        ));
    }
}
