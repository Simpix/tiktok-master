//! Pure-Rust ISO BMFF (MP4) read-only inspector & streaming SHA-256 packet verifier.
//!
//! `udta` is intentionally kept opaque (never recursed into) because its child
//! `meta` is a FullBox with a 4-byte version/flags prefix.

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const COPY_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct TopBox {
    pub box_type: [u8; 4],
    pub offset: u64,
    pub size: u64,
    pub header_size: u64,
    pub is_eof: bool,
}

impl TopBox {
    pub fn type_str(&self) -> String {
        String::from_utf8_lossy(&self.box_type).into_owned()
    }
}

#[derive(Debug, Clone)]
pub struct Mp4Box {
    pub box_type: [u8; 4],
    pub payload: Vec<u8>,
    pub children: Option<Vec<Mp4Box>>,
}

impl Mp4Box {
    pub fn find(&self, path: &[&[u8; 4]]) -> Option<&Mp4Box> {
        let mut cur = self;
        for seg in path {
            let children = cur.children.as_ref()?;
            cur = children.iter().find(|c| &c.box_type == *seg)?;
        }
        Some(cur)
    }

    pub fn find_all(&self, box_type: &[u8; 4]) -> Vec<&Mp4Box> {
        match &self.children {
            Some(children) => children.iter().filter(|c| &c.box_type == box_type).collect(),
            None => Vec::new(),
        }
    }

    pub fn require(&self, path: &[&[u8; 4]]) -> Result<&Mp4Box, String> {
        self.find(path).ok_or_else(|| {
            let joined = path
                .iter()
                .map(|p| String::from_utf8_lossy(*p).into_owned())
                .collect::<Vec<_>>()
                .join("/");
            format!("Отсутствует обязательный MP4-бокс: {joined}")
        })
    }
}

#[inline]
fn u16_be(buf: &[u8], off: usize) -> Result<u16, String> {
    let bytes: [u8; 2] = buf
        .get(off..off + 2)
        .ok_or_else(|| "Неожиданный конец MP4-таблицы (u16)".to_string())?
        .try_into()
        .unwrap();
    Ok(u16::from_be_bytes(bytes))
}

#[inline]
fn u32_be(buf: &[u8], off: usize) -> Result<u32, String> {
    let bytes: [u8; 4] = buf
        .get(off..off + 4)
        .ok_or_else(|| "Неожиданный конец MP4-таблицы (u32)".to_string())?
        .try_into()
        .unwrap();
    Ok(u32::from_be_bytes(bytes))
}

#[inline]
fn u64_be(buf: &[u8], off: usize) -> Result<u64, String> {
    let bytes: [u8; 8] = buf
        .get(off..off + 8)
        .ok_or_else(|| "Неожиданный конец MP4-таблицы (u64)".to_string())?
        .try_into()
        .unwrap();
    Ok(u64::from_be_bytes(bytes))
}

#[inline]
fn is_container(t: &[u8; 4]) -> bool {
    matches!(
        t,
        b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"edts" | b"dinf"
    )
}

#[inline]
fn is_fragment(t: &[u8; 4]) -> bool {
    matches!(t, b"moof" | b"mfra" | b"sidx" | b"ssix")
}

#[inline]
fn is_forbidden_enc(t: &[u8; 4]) -> bool {
    matches!(
        t,
        b"mvex" | b"pssh" | b"senc" | b"saio" | b"saiz" | b"iloc" | b"encv" | b"enca" | b"tenc" | b"sinf"
    )
}

pub fn read_top_boxes(path: &Path) -> Result<(Vec<TopBox>, u64), String> {
    let mut f = File::open(path).map_err(|e| format!("Не удалось открыть файл: {e}"))?;
    let file_size = f.metadata().map_err(|e| e.to_string())?.len();
    let mut boxes = Vec::new();
    let mut pos: u64 = 0;

    while pos < file_size {
        if boxes.len() > 10_000 {
            return Err("Слишком много верхнеуровневых боксов MP4.".into());
        }
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut head = [0u8; 16];
        let avail = (file_size - pos).min(16) as usize;
        f.read_exact(&mut head[..avail])
            .map_err(|_| "Обрезанный заголовок MP4-бокса.".to_string())?;
        if avail < 8 {
            return Err("Обрезанный заголовок MP4-бокса.".into());
        }
        let sz32 = u32_be(&head, 0)? as u64;
        let box_type: [u8; 4] = head[4..8].try_into().unwrap();
        let (size, header_size, is_eof) = if sz32 == 1 {
            if avail < 16 {
                return Err("Обрезанный 64-битный заголовок MP4-бокса.".into());
            }
            (u64_be(&head, 8)?, 16u64, false)
        } else if sz32 == 0 {
            (file_size - pos, 8u64, true)
        } else {
            (sz32, 8u64, false)
        };
        if size < header_size || pos.saturating_add(size) > file_size {
            return Err(format!(
                "Некорректный размер бокса {} на смещении {pos}.",
                String::from_utf8_lossy(&box_type)
            ));
        }
        boxes.push(TopBox {
            box_type,
            offset: pos,
            size,
            header_size,
            is_eof,
        });
        pos += size;
    }

    Ok((boxes, file_size))
}

pub fn parse_boxes(data: &[u8], depth: usize) -> Result<Vec<Mp4Box>, String> {
    if depth > 16 {
        return Err("Превышена глубина вложенности MP4-боксов.".into());
    }
    let mut boxes = Vec::new();
    let mut pos = 0usize;
    let total = data.len();

    while pos < total {
        if pos + 8 > total {
            return Err("Обрезанный вложенный заголовок MP4.".into());
        }
        let sz32 = u32_be(data, pos)? as usize;
        let box_type: [u8; 4] = data[pos + 4..pos + 8].try_into().unwrap();
        let (size, hdr) = if sz32 == 1 {
            if pos + 16 > total {
                return Err("Обрезанный 64-битный вложенный заголовок MP4.".into());
            }
            (u64_be(data, pos + 8)? as usize, 16usize)
        } else if sz32 == 0 {
            (total - pos, 8usize)
        } else {
            (sz32, 8usize)
        };
        if size < hdr || pos.saturating_add(size) > total {
            return Err(format!(
                "Некорректный размер вложенного бокса {}.",
                String::from_utf8_lossy(&box_type)
            ));
        }
        let payload = data[pos + hdr..pos + size].to_vec();
        let children = if is_container(&box_type) {
            Some(parse_boxes(&payload, depth + 1)?)
        } else {
            None
        };
        boxes.push(Mp4Box {
            box_type,
            payload,
            children,
        });
        pos += size;
    }
    Ok(boxes)
}

fn check_no_encrypted(node: &Mp4Box) -> Result<(), String> {
    if is_forbidden_enc(&node.box_type) {
        return Err(format!(
            "Обнаружен неподдерживаемый DRM/фрагментированный бокс: {}",
            String::from_utf8_lossy(&node.box_type)
        ));
    }
    if let Some(children) = &node.children {
        for c in children {
            check_no_encrypted(c)?;
        }
    }
    Ok(())
}

pub fn load_moov_tree(path: &Path) -> Result<(Vec<TopBox>, u64, TopBox, Mp4Box), String> {
    let (tops, file_size) = read_top_boxes(path)?;
    if tops.iter().any(|b| is_fragment(&b.box_type)) {
        return Err("Фрагментированный MP4 (moof/mfra/sidx).".into());
    }
    let moovs: Vec<&TopBox> = tops.iter().filter(|b| &b.box_type == b"moov").collect();
    let has_mdat = tops.iter().any(|b| &b.box_type == b"mdat");
    if moovs.len() != 1 || !has_mdat {
        return Err("MP4 должен содержать ровно один бокс moov и хотя бы один mdat.".into());
    }
    let moov_top = moovs[0].clone();
    if moov_top.size > 256 * 1024 * 1024 {
        return Err("Бокс moov слишком большой (>256 МБ).".into());
    }
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(moov_top.offset))
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; moov_top.size as usize];
    f.read_exact(&mut buf).map_err(|e| e.to_string())?;
    let mut parsed = parse_boxes(&buf, 0)?;
    let root = parsed.remove(0);
    check_no_encrypted(&root)?;
    Ok((tops, file_size, moov_top, root))
}

pub fn is_faststart(tops: &[TopBox]) -> bool {
    let moov_idx = tops.iter().position(|b| &b.box_type == b"moov");
    let mdat_idx = tops.iter().position(|b| &b.box_type == b"mdat");
    matches!((moov_idx, mdat_idx), (Some(m), Some(d)) if m < d)
}

pub fn track_handler(trak: &Mp4Box) -> Result<[u8; 4], String> {
    let hdlr = trak.require(&[b"mdia", b"hdlr"])?;
    hdlr.payload
        .get(8..12)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| "Некорректный бокс hdlr.".to_string())
}

pub fn read_stsz_sizes(stbl: &Mp4Box) -> Result<Vec<u64>, String> {
    let stsz = stbl.find(&[b"stsz"]);
    let stz2 = stbl.find(&[b"stz2"]);
    if let (Some(b), None) = (stsz, stz2) {
        let p = &b.payload;
        if p.len() < 12 || p[0] != 0 {
            return Err("Неподдерживаемая таблица stsz.".into());
        }
        let uniform = u32_be(p, 4)? as u64;
        let count = u32_be(p, 8)? as usize;
        if count == 0 {
            return Err("Дорожка содержит 0 сэмплов.".into());
        }
        if uniform > 0 {
            return Ok(vec![uniform; count]);
        }
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            out.push(u32_be(p, 12 + i * 4)? as u64);
        }
        return Ok(out);
    }
    if let (None, Some(b)) = (stsz, stz2) {
        let p = &b.payload;
        if p.len() < 12 || p[0] != 0 {
            return Err("Неподдерживаемая таблица stz2.".into());
        }
        let width = p[7];
        let count = u32_be(p, 8)? as usize;
        let mut out = Vec::with_capacity(count);
        match width {
            4 => {
                for i in 0..count {
                    let byte = *p.get(12 + (i >> 1)).ok_or("Обрезанный stz2")?;
                    let v = if i % 2 == 0 { byte >> 4 } else { byte & 0xF };
                    out.push(v as u64);
                }
            }
            8 => {
                for i in 0..count {
                    out.push(*p.get(12 + i).ok_or("Обрезанный stz2")? as u64);
                }
            }
            16 => {
                for i in 0..count {
                    out.push(u16_be(p, 12 + i * 2)? as u64);
                }
            }
            _ => return Err(format!("Неподдерживаемая ширина stz2: {width}")),
        }
        return Ok(out);
    }
    Err("Отсутствует таблица stsz/stz2.".into())
}

pub fn read_chunk_offsets(stbl: &Mp4Box) -> Result<Vec<u64>, String> {
    let stco = stbl.find(&[b"stco"]);
    let co64 = stbl.find(&[b"co64"]);
    if let (Some(b), None) = (stco, co64) {
        let cnt = u32_be(&b.payload, 4)? as usize;
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            out.push(u32_be(&b.payload, 8 + i * 4)? as u64);
        }
        return Ok(out);
    }
    if let (None, Some(b)) = (stco, co64) {
        let cnt = u32_be(&b.payload, 4)? as usize;
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            out.push(u64_be(&b.payload, 8 + i * 8)?);
        }
        return Ok(out);
    }
    Err("Отсутствует таблица stco/co64.".into())
}

pub fn read_stsc(stbl: &Mp4Box) -> Result<Vec<(u32, u32, u32)>, String> {
    let stsc = stbl.require(&[b"stsc"])?;
    let cnt = u32_be(&stsc.payload, 4)? as usize;
    let mut out = Vec::with_capacity(cnt);
    for i in 0..cnt {
        let off = 8 + i * 12;
        out.push((
            u32_be(&stsc.payload, off)?,
            u32_be(&stsc.payload, off + 4)?,
            u32_be(&stsc.payload, off + 8)?,
        ));
    }
    Ok(out)
}

pub fn expand_sample_locations(stbl: &Mp4Box) -> Result<Vec<(u64, u64)>, String> {
    let sizes = read_stsz_sizes(stbl)?;
    let offsets = read_chunk_offsets(stbl)?;
    let runs = read_stsc(stbl)?;
    let n_chunks = offsets.len() as u32;
    let mut locs = Vec::with_capacity(sizes.len());
    let mut si = 0usize;

    for (ri, &(first_chunk, spc, _sdi)) in runs.iter().enumerate() {
        let last_chunk = if ri + 1 < runs.len() {
            runs[ri + 1].0 - 1
        } else {
            n_chunks
        };
        for ch in first_chunk..=last_chunk {
            if ch == 0 || ch > n_chunks {
                return Err("stsc ссылается на несуществующий чанк.".into());
            }
            let mut pos = offsets[(ch - 1) as usize];
            for _ in 0..spc {
                if si >= sizes.len() {
                    break;
                }
                let sz = sizes[si];
                locs.push((pos, sz));
                pos += sz;
                si += 1;
            }
        }
    }
    if locs.len() != sizes.len() {
        return Err("Несовпадение числа сэмплов в таблицах MP4.".into());
    }
    Ok(locs)
}

pub fn hash_track_samples(path: &Path, trak: &Mp4Box) -> Result<(usize, String), String> {
    let stbl = trak.require(&[b"mdia", b"minf", b"stbl"])?;
    let locs = expand_sample_locations(stbl)?;
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; COPY_CHUNK];

    for (offset, size) in &locs {
        f.seek(SeekFrom::Start(*offset)).map_err(|e| e.to_string())?;
        let mut left = *size as usize;
        while left > 0 {
            let chunk = left.min(COPY_CHUNK);
            f.read_exact(&mut buf[..chunk])
                .map_err(|_| "Неожиданный конец файла при подсчёте SHA-256.".to_string())?;
            hasher.update(&buf[..chunk]);
            left -= chunk;
        }
    }

    Ok((locs.len(), hex::encode(hasher.finalize())))
}

pub fn hash_first_track(path: &Path, handler: &[u8; 4]) -> Option<(usize, String)> {
    let (_, _, _, moov) = load_moov_tree(path).ok()?;
    for trak in moov.find_all(b"trak") {
        if track_handler(trak).ok().as_ref() == Some(handler) {
            return hash_track_samples(path, trak).ok();
        }
    }
    None
}
