//! Vorbis I PCM synthesis, pure Rust: setup-header parsing
//! (codebooks with Huffman + VQ lookup, floors, residues,
//! mappings, modes), floor-1 curve decode/render, residue
//! types 0/1/2, channel coupling, IMDCT with the Vorbis window
//! and overlap-add.
//!
//! Honest scope:
//! - Floor 1 (what every encoder since ~2002 emits, including
//!   libvorbis) and floor 0 (LSP curve synthesis, spec §6)
//!   both synthesize. Floor 0 has no encoder fixture — no
//!   maintained encoder emits it — so it is verified against
//!   the spec's curve-computation formula with independently
//!   computed vectors and a synthetic packet/setup round-trip,
//!   not against a reference decode.
//! - The IMDCT is a direct O(n^2) kernel with a precomputed
//!   cosine table per block size (8 MiB for a 2048 block). It is
//!   correct but not fast; an FFT-based IMDCT is future work and
//!   the table is built lazily per decoder, not at startup.
//! - Seek re-decodes from the first packet and discards (exact,
//!   O(position)); the granule seek map in [`crate::ogg`] can
//!   shortcut this later once packet-granule trimming is wired.
//! - A packet that fails to decode (corrupt Huffman/VQ data) is
//!   dropped and counted in [`VorbisDecoder::dropped_packets`],
//!   mirroring libvorbis packet rejection, rather than aborting
//!   the whole stream. Setup/header corruption is a hard error.
//!
//! Implemented from the Vorbis I specification (xiph.org/vorbis
//! doc/Vorbis_I_spec.html): codebook codeword assignment
//! (§3.2.1), floor-1 decode and curve rendering (§7.2), residue
//! decode (§8.6), mapping/coupling (§4.3, §7.3 packet decode),
//! window (§1.3.2) and IMDCT (§1.3.2 / §9.3).
//!
//! Validation (FFmpeg/libvorbis as oracle only, never a build
//! or runtime dependency): against FFmpeg's decode of
//! libvorbis encodes — stereo chirp/harmonics q3, stereo
//! transient clicks q4, mono q0 at 22.05 kHz, stereo pink noise
//! q6 at 48 kHz, and the 440 Hz fixture in `tests/fixtures/` —
//! output matches at 124–134 dB SNR (f32 rounding level) with
//! exact granule frame counts. The fixture's FFmpeg decode
//! stops 128 frames short of its 11025-frame granule; the
//! overlapping region matches at 133 dB and this decoder
//! outputs the full granule length.

use std::collections::HashMap;

use crate::decoder::{AudioFormat, DecodeError, DecodeResult, Decoder};

/// `ilog` from the spec: position of the highest set bit, with
/// ilog(0) = 0.
pub fn ilog(mut n: u32) -> u32 {
    let mut r = 0;
    while n > 0 {
        r += 1;
        n >>= 1;
    }
    r
}

/// LSB-first bit reader over one packet (Vorbis packs bits
/// low-end first within each byte).
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // bit position
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn bits_read(&self) -> usize {
        self.pos
    }
    pub fn read(&mut self, bits: u32) -> Option<u32> {
        if bits == 0 {
            return Some(0);
        }
        if bits > 32 || self.pos + bits as usize > self.data.len() * 8 {
            return None;
        }
        let mut v = 0u32;
        for i in 0..bits {
            let byte = self.data[self.pos >> 3];
            let bit = (byte >> (self.pos & 7)) & 1;
            v |= (bit as u32) << i;
            self.pos += 1;
        }
        Some(v)
    }
    fn need(&mut self, bits: u32) -> DecodeResult<u32> {
        self.read(bits)
            .ok_or_else(|| DecodeError::Invalid("Vorbis packet truncated".into()))
    }
    fn flag(&mut self) -> DecodeResult<bool> {
        Ok(self.need(1)? == 1)
    }
}

/// Vorbis 32-bit float (spec §3.2.2): 1 sign bit, 10 exponent
/// bits, 21 mantissa bits, no implicit leading one.
pub fn float32_unpack(x: u32) -> f32 {
    let mantissa = (x & 0x001F_FFFF) as i32;
    let mantissa = if x & 0x8000_0000 != 0 {
        -mantissa
    } else {
        mantissa
    };
    let exponent = ((x >> 21) & 0x3FF) as i32;
    // value = mantissa * 2^(exponent - 788)
    (mantissa as f64 * 2f64.powi(exponent - 788)) as f32
}

/// Largest `v` with `v^dimensions <= entries` (spec
/// `lookup1_values`).
fn lookup1_values(entries: u32, dimensions: u32) -> u32 {
    if dimensions == 0 {
        return 0;
    }
    let mut v = 1u32;
    while let Some(p) = (v + 1).checked_pow(dimensions) {
        if p > entries {
            break;
        }
        v += 1;
    }
    v
}

#[derive(Clone, Debug)]
pub struct Codebook {
    pub dimensions: u32,
    pub entries: u32,
    /// Codeword length per entry, 0 = unused (sparse books).
    pub lengths: Vec<u8>,
    pub lookup_type: u32,
    pub minimum_value: f32,
    pub delta_value: f32,
    pub value_bits: u32,
    pub sequence_p: bool,
    pub multiplicands: Vec<u32>,
    pub lookup_values: u32,
    /// (length, codeword as read LSB-first) -> entry number.
    decode_map: HashMap<(u8, u32), u32>,
    max_len: u8,
}

impl Codebook {
    /// Assign codewords from lengths using the spec's marker
    /// algorithm (§3.2.1): entries in order claim the next node
    /// at their length; the stored codeword is bit-reversed so
    /// LSB-first reading accumulates it directly.
    fn build_decode_map(lengths: &[u8]) -> DecodeResult<(HashMap<(u8, u32), u32>, u8)> {
        let mut marker = [0u32; 33];
        let mut map = HashMap::new();
        let mut max_len = 0u8;
        let mut used = 0usize;
        for (entry, &length) in lengths.iter().enumerate() {
            if length == 0 {
                continue;
            }
            if length > 32 {
                return Err(DecodeError::Invalid(format!(
                    "Vorbis codebook codeword length {length} > 32"
                )));
            }
            let length = length as usize;
            let node = marker[length];
            if used > 0 && node == 0 {
                return Err(DecodeError::Invalid(
                    "Vorbis codebook is overpopulated".into(),
                ));
            }
            // Bit-reverse the node value over `length` bits.
            let mut rev = 0u32;
            for j in 0..length {
                rev = (rev << 1) | ((node >> j) & 1);
            }
            map.insert((length as u8, rev), entry as u32);
            max_len = max_len.max(length as u8);
            used += 1;
            // Update the tree markers (spec/libvorbis algorithm).
            for j in (1..=length).rev() {
                if marker[j] & 1 != 0 {
                    if j == 1 {
                        marker[1] += 1;
                    } else {
                        marker[j] = marker[j - 1] << 1;
                    }
                    break;
                }
                marker[j] += 1;
            }
            // Prune: short-circuit nodes above this length that
            // dangled from the claimed node.
            let mut claimed = node;
            for j in length + 1..33 {
                if (marker[j] >> 1) == claimed {
                    claimed = marker[j];
                    marker[j] = marker[j - 1] << 1;
                } else {
                    break;
                }
            }
        }
        Ok((map, max_len))
    }

    /// Decode one Huffman scalar (entry number).
    pub fn decode_scalar(&self, r: &mut BitReader<'_>) -> DecodeResult<u32> {
        let mut code = 0u32;
        for len in 1..=self.max_len {
            let bit = r.need(1)?;
            code |= bit << (len - 1);
            if let Some(&entry) = self.decode_map.get(&(len, code)) {
                return Ok(entry);
            }
        }
        Err(DecodeError::Invalid(
            "Vorbis Huffman codeword not in codebook".into(),
        ))
    }

    /// VQ vector for an entry (spec §3.2.1 lookup types 1/2).
    /// `None` for lookup type 0 (scalar-only books).
    pub fn vector(&self, entry: u32) -> Option<Vec<f32>> {
        let dim = self.dimensions as usize;
        if self.lookup_type == 0 || entry >= self.entries {
            return None;
        }
        let mut out = vec![0.0f32; dim];
        let mut last = 0.0f32;
        match self.lookup_type {
            1 => {
                let mut index_divisor = 1u32;
                for slot in out.iter_mut() {
                    let offset = (entry / index_divisor) % self.lookup_values.max(1);
                    let mult = *self.multiplicands.get(offset as usize)? as f32;
                    let value = mult * self.delta_value + self.minimum_value + last;
                    *slot = value;
                    if self.sequence_p {
                        last = value;
                    }
                    index_divisor = index_divisor.saturating_mul(self.lookup_values.max(1));
                }
            }
            2 => {
                let base = entry as usize * dim;
                for (i, slot) in out.iter_mut().enumerate() {
                    let mult = *self.multiplicands.get(base + i)? as f32;
                    let value = mult * self.delta_value + self.minimum_value + last;
                    *slot = value;
                    if self.sequence_p {
                        last = value;
                    }
                }
            }
            _ => return None,
        }
        Some(out)
    }
}

#[derive(Clone, Debug)]
pub struct Floor0 {
    pub order: u32,
    pub rate: u32,
    pub bark_map_size: u32,
    pub amplitude_bits: u32,
    pub amplitude_offset: u32,
    pub books: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Floor1 {
    pub partitions: usize,
    pub partition_classes: Vec<u32>,
    pub class_dimensions: Vec<u32>,
    pub class_subclasses: Vec<u32>,
    pub class_masterbooks: Vec<Option<u8>>,
    /// [class][subclass] -> book number, None = unused.
    pub subclass_books: Vec<Vec<Option<u8>>>,
    /// Actual multiplier, 1..=4.
    pub multiplier: u32,
    pub range_bits: u32,
    pub x_list: Vec<u32>,
}

#[derive(Clone, Debug)]
pub enum Floor {
    Zero(Floor0),
    One(Floor1),
}

impl Floor {
    pub fn is_floor0(&self) -> bool {
        matches!(self, Floor::Zero(_))
    }
}

#[derive(Clone, Debug)]
pub struct Residue {
    pub residue_type: u32,
    pub begin: u32,
    pub end: u32,
    pub partition_size: u32,
    pub classifications: u32,
    pub classbook: u8,
    /// [classification][stage] -> book, None = stage absent.
    pub books: Vec<[Option<u8>; 8]>,
}

#[derive(Clone, Copy, Debug)]
pub struct Submap {
    pub floor: u8,
    pub residue: u8,
}

#[derive(Clone, Debug)]
pub struct Mapping {
    pub submaps: Vec<Submap>,
    /// (magnitude channel, angle channel) coupling steps.
    pub coupling: Vec<(usize, usize)>,
    /// Submap index per channel.
    pub mux: Vec<usize>,
}

#[derive(Clone, Copy, Debug)]
pub struct Mode {
    pub blockflag: bool,
    pub window_type: u32,
    pub transform_type: u32,
    pub mapping: u8,
}

#[derive(Clone, Debug)]
pub struct VorbisSetup {
    pub channels: u16,
    pub sample_rate: u32,
    /// [short, long] block sizes.
    pub block_sizes: [u32; 2],
    pub codebooks: Vec<Codebook>,
    pub floors: Vec<Floor>,
    pub residues: Vec<Residue>,
    pub mappings: Vec<Mapping>,
    pub modes: Vec<Mode>,
}

impl VorbisSetup {
    pub fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: self.sample_rate,
            channels: self.channels,
        }
    }

    /// Parse the identification + setup header packets (packets
    /// 0 and 2 of the logical stream; the comment packet between
    /// them is handled by [`crate::ogg`]).
    pub fn parse(id_packet: &[u8], setup_packet: &[u8]) -> DecodeResult<Self> {
        if id_packet.len() < 30 || !id_packet.starts_with(b"\x01vorbis") {
            return Err(DecodeError::Invalid(
                "not a Vorbis identification header".into(),
            ));
        }
        let channels = id_packet[11] as u16;
        let sample_rate = u32::from_le_bytes(id_packet[12..16].try_into().unwrap());
        if channels == 0 || channels > 64 || !(1_000..=768_000).contains(&sample_rate) {
            return Err(DecodeError::Invalid(format!(
                "Vorbis identification header: {channels} channels, {sample_rate} Hz"
            )));
        }
        let blocksizes = id_packet[28];
        let block_sizes = [1u32 << (blocksizes & 0x0F), 1u32 << (blocksizes >> 4)];
        if block_sizes[0] > block_sizes[1] || block_sizes[0] < 64 || block_sizes[1] > 8192 {
            return Err(DecodeError::Invalid(format!(
                "Vorbis block sizes {}/{} out of range",
                block_sizes[0], block_sizes[1]
            )));
        }
        if !setup_packet.starts_with(b"\x05vorbis") {
            return Err(DecodeError::Invalid("not a Vorbis setup header".into()));
        }
        let mut r = BitReader::new(&setup_packet[7..]);
        let bad = |what: &str| DecodeError::Invalid(format!("Vorbis setup header: {what}"));

        // ---- codebooks ----
        let codebook_count = r.need(8)? as usize + 1;
        let mut codebooks = Vec::with_capacity(codebook_count);
        let mut total_entries = 0usize;
        for _ in 0..codebook_count {
            if r.need(24)? != 0x56_4342 {
                return Err(bad("codebook sync pattern mismatch"));
            }
            let dimensions = r.need(16)?;
            let entries = r.need(24)?;
            // Ordered lengths encode millions of entries in
            // a few bits; without a tight cap a tiny setup
            // packet amplifies into huge length tables and
            // decode maps. Real books are far smaller.
            if dimensions > 1024 || entries > 262_144 {
                return Err(bad("codebook dimensions/entries implausible"));
            }
            total_entries += entries as usize;
            if total_entries > 1_048_576 {
                return Err(bad("codebook entries total implausible"));
            }
            let mut lengths = vec![0u8; entries as usize];
            if r.flag()? {
                // Ordered codeword lengths.
                let mut current = r.need(5)? + 1;
                let mut count = 0u32;
                while count < entries {
                    let bits = ilog(entries - count);
                    let run = r.need(bits)?;
                    if count + run > entries || current > 32 {
                        return Err(bad("ordered codeword lengths overrun entries"));
                    }
                    for slot in &mut lengths[count as usize..(count + run) as usize] {
                        *slot = current as u8;
                    }
                    count += run;
                    current += 1;
                }
            } else {
                let sparse = r.flag()?;
                for slot in lengths.iter_mut() {
                    if !sparse || r.flag()? {
                        *slot = (r.need(5)? + 1) as u8;
                    }
                }
            }
            let lookup_type = r.need(4)?;
            if lookup_type > 2 {
                return Err(bad("codebook lookup type > 2"));
            }
            let (mut minimum_value, mut delta_value) = (0.0f32, 0.0f32);
            let (mut value_bits, mut sequence_p) = (0u32, false);
            let mut multiplicands = Vec::new();
            let mut lookup_values = 0u32;
            if lookup_type != 0 {
                minimum_value = float32_unpack(r.need(32)?);
                delta_value = float32_unpack(r.need(32)?);
                value_bits = r.need(4)? + 1;
                sequence_p = r.flag()?;
                let count = if lookup_type == 1 {
                    lookup_values = lookup1_values(entries, dimensions);
                    lookup_values as usize
                } else {
                    (entries as usize).saturating_mul(dimensions as usize)
                };
                if count > 1 << 22 {
                    return Err(bad("codebook multiplicand count implausible"));
                }
                // Reserve only what the remaining packet bits
                // could actually supply.
                let remaining = (setup_packet.len() * 8).saturating_sub(r.bits_read());
                multiplicands.reserve(count.min(remaining / value_bits.max(1) as usize + 1));
                for _ in 0..count {
                    multiplicands.push(r.need(value_bits)?);
                }
            }
            let (decode_map, max_len) = Codebook::build_decode_map(&lengths)?;
            codebooks.push(Codebook {
                dimensions,
                entries,
                lengths,
                lookup_type,
                minimum_value,
                delta_value,
                value_bits,
                sequence_p,
                multiplicands,
                lookup_values,
                decode_map,
                max_len,
            });
        }

        // ---- time domain placeholders (must be zero) ----
        let times = r.need(6)? + 1;
        for _ in 0..times {
            if r.need(16)? != 0 {
                return Err(bad("nonzero time-domain transform placeholder"));
            }
        }

        // ---- floors ----
        let floor_count = r.need(6)? as usize + 1;
        let mut floors = Vec::with_capacity(floor_count);
        for _ in 0..floor_count {
            match r.need(16)? {
                0 => {
                    let order = r.need(8)?;
                    let rate = r.need(16)?;
                    let bark_map_size = r.need(16)?;
                    let amplitude_bits = r.need(6)?;
                    let amplitude_offset = r.need(8)?;
                    let book_count = r.need(4)? as usize + 1;
                    let mut books = Vec::with_capacity(book_count);
                    for _ in 0..book_count {
                        books.push(r.need(8)? as u8);
                    }
                    floors.push(Floor::Zero(Floor0 {
                        order,
                        rate,
                        bark_map_size,
                        amplitude_bits,
                        amplitude_offset,
                        books,
                    }));
                }
                1 => {
                    let partitions = r.need(5)? as usize;
                    let mut partition_classes = Vec::with_capacity(partitions);
                    let mut max_class = 0u32;
                    for _ in 0..partitions {
                        let class = r.need(4)?;
                        partition_classes.push(class);
                        max_class = max_class.max(class);
                    }
                    let class_count = if partitions == 0 {
                        0
                    } else {
                        max_class as usize + 1
                    };
                    let mut class_dimensions = Vec::with_capacity(class_count);
                    let mut class_subclasses = Vec::with_capacity(class_count);
                    let mut class_masterbooks = Vec::with_capacity(class_count);
                    let mut subclass_books = Vec::with_capacity(class_count);
                    for _ in 0..class_count {
                        class_dimensions.push(r.need(3)? + 1);
                        let subclasses = r.need(2)?;
                        class_subclasses.push(subclasses);
                        if subclasses != 0 {
                            class_masterbooks.push(Some(r.need(8)? as u8));
                        } else {
                            class_masterbooks.push(None);
                        }
                        let mut books = Vec::with_capacity(1usize << subclasses);
                        for _ in 0..(1usize << subclasses) {
                            let book = r.need(8)? as i32 - 1;
                            books.push(if book < 0 { None } else { Some(book as u8) });
                        }
                        subclass_books.push(books);
                    }
                    let multiplier = r.need(2)? + 1;
                    let range_bits = r.need(4)?;
                    let mut x_list = vec![0u32, 1u32 << range_bits];
                    for &class in &partition_classes {
                        for _ in 0..class_dimensions[class as usize] {
                            x_list.push(r.need(range_bits)?);
                        }
                    }
                    floors.push(Floor::One(Floor1 {
                        partitions,
                        partition_classes,
                        class_dimensions,
                        class_subclasses,
                        class_masterbooks,
                        subclass_books,
                        multiplier,
                        range_bits,
                        x_list,
                    }));
                }
                other => {
                    return Err(DecodeError::Unsupported(format!(
                        "Vorbis floor type {other} (only floor 0/1 exist in Vorbis I)"
                    )))
                }
            }
        }

        // ---- residues ----
        let residue_count = r.need(6)? as usize + 1;
        let mut residues = Vec::with_capacity(residue_count);
        for _ in 0..residue_count {
            let residue_type = r.need(16)?;
            if residue_type > 2 {
                return Err(bad("residue type > 2"));
            }
            let begin = r.need(24)?;
            let end = r.need(24)?;
            let partition_size = r.need(24)? + 1;
            let classifications = r.need(6)? + 1;
            let classbook = r.need(8)? as u8;
            let mut cascade = Vec::with_capacity(classifications as usize);
            for _ in 0..classifications {
                let low = r.need(3)?;
                let high = if r.flag()? { r.need(5)? } else { 0 };
                cascade.push((high << 3) | low);
            }
            let mut books = Vec::with_capacity(classifications as usize);
            for &bits in &cascade {
                let mut stages = [None; 8];
                for (stage, slot) in stages.iter_mut().enumerate() {
                    if bits & (1 << stage) != 0 {
                        *slot = Some(r.need(8)? as u8);
                    }
                }
                books.push(stages);
            }
            residues.push(Residue {
                residue_type,
                begin,
                end,
                partition_size,
                classifications,
                classbook,
                books,
            });
        }

        // ---- mappings ----
        let mapping_count = r.need(6)? as usize + 1;
        let mut mappings = Vec::with_capacity(mapping_count);
        for _ in 0..mapping_count {
            if r.need(16)? != 0 {
                return Err(bad("mapping type other than 0"));
            }
            let submap_count = if r.flag()? { r.need(4)? + 1 } else { 1 } as usize;
            let mut coupling = Vec::new();
            if r.flag()? {
                let steps = r.need(8)? + 1;
                let channel_bits = ilog(channels as u32 - 1);
                for _ in 0..steps {
                    let magnitude = r.need(channel_bits)? as usize;
                    let angle = r.need(channel_bits)? as usize;
                    if magnitude >= channels as usize
                        || angle >= channels as usize
                        || magnitude == angle
                    {
                        return Err(bad("coupling step channel out of range"));
                    }
                    coupling.push((magnitude, angle));
                }
            }
            if r.need(2)? != 0 {
                return Err(bad("mapping reserved bits nonzero"));
            }
            let mut mux = vec![0usize; channels as usize];
            if submap_count > 1 {
                for slot in mux.iter_mut() {
                    *slot = r.need(4)? as usize;
                    if *slot >= submap_count {
                        return Err(bad("channel mux submap out of range"));
                    }
                }
            }
            let mut submaps = Vec::with_capacity(submap_count);
            for _ in 0..submap_count {
                let _time_config = r.need(8)?;
                let floor = r.need(8)? as u8;
                let residue = r.need(8)? as u8;
                submaps.push(Submap { floor, residue });
            }
            mappings.push(Mapping {
                submaps,
                coupling,
                mux,
            });
        }

        // ---- modes ----
        let mode_count = r.need(6)? as usize + 1;
        let mut modes = Vec::with_capacity(mode_count);
        for _ in 0..mode_count {
            let blockflag = r.flag()?;
            let window_type = r.need(16)?;
            let transform_type = r.need(16)?;
            let mapping = r.need(8)? as u8;
            modes.push(Mode {
                blockflag,
                window_type,
                transform_type,
                mapping,
            });
        }
        if !r.flag()? {
            return Err(bad("setup framing bit not set"));
        }

        let setup = VorbisSetup {
            channels,
            sample_rate,
            block_sizes,
            codebooks,
            floors,
            residues,
            mappings,
            modes,
        };
        setup.validate_references()?;
        Ok(setup)
    }

    fn validate_references(&self) -> DecodeResult<()> {
        let bad = |what: String| DecodeError::Invalid(format!("Vorbis setup header: {what}"));
        let book_ok = |b: u8| (b as usize) < self.codebooks.len();
        for floor in &self.floors {
            match floor {
                Floor::Zero(f) => {
                    for &b in &f.books {
                        if !book_ok(b) {
                            return Err(bad(format!("floor 0 book {b} out of range")));
                        }
                    }
                }
                Floor::One(f) => {
                    for mb in f.class_masterbooks.iter().flatten() {
                        if !book_ok(*mb) {
                            return Err(bad(format!("floor 1 masterbook {mb} out of range")));
                        }
                    }
                    for books in &f.subclass_books {
                        for b in books.iter().flatten() {
                            if !book_ok(*b) {
                                return Err(bad(format!("floor 1 book {b} out of range")));
                            }
                        }
                    }
                }
            }
        }
        for residue in &self.residues {
            if !book_ok(residue.classbook) {
                return Err(bad(format!(
                    "residue classbook {} out of range",
                    residue.classbook
                )));
            }
            for stages in &residue.books {
                for b in stages.iter().flatten() {
                    if !book_ok(*b) {
                        return Err(bad(format!("residue book {b} out of range")));
                    }
                }
            }
        }
        for mapping in &self.mappings {
            for submap in &mapping.submaps {
                if submap.floor as usize >= self.floors.len() {
                    return Err(bad(format!("mapping floor {} out of range", submap.floor)));
                }
                if submap.residue as usize >= self.residues.len() {
                    return Err(bad(format!(
                        "mapping residue {} out of range",
                        submap.residue
                    )));
                }
            }
        }
        for mode in &self.modes {
            if mode.mapping as usize >= self.mappings.len() {
                return Err(bad(format!("mode mapping {} out of range", mode.mapping)));
            }
            if mode.window_type != 0 || mode.transform_type != 0 {
                return Err(DecodeError::Unsupported(format!(
                    "Vorbis mode window/transform type {}/{} (only 0/0 exist in Vorbis I)",
                    mode.window_type, mode.transform_type
                )));
            }
        }
        Ok(())
    }

    /// Why synthesis cannot run for this setup, if it cannot.
    /// Floor 0 and floor 1 both synthesize; the remaining gap
    /// is a malformed floor-0 configuration (zero order/rate/
    /// bark map, or a book that cannot yield VQ vectors).
    pub fn synthesis_gap(&self) -> Option<String> {
        for mapping in &self.mappings {
            for submap in &mapping.submaps {
                if let Floor::Zero(f) = &self.floors[submap.floor as usize] {
                    if f.order == 0 || f.rate == 0 || f.bark_map_size == 0 {
                        return Some(format!(
                            "Ogg Vorbis floor 0 config is degenerate (order {}, rate {}, bark map {})",
                            f.order, f.rate, f.bark_map_size
                        ));
                    }
                    if f.amplitude_bits == 0 || f.amplitude_bits > 32 {
                        return Some(format!(
                            "Ogg Vorbis floor 0 amplitude bits {} out of range",
                            f.amplitude_bits
                        ));
                    }
                    if f.books.is_empty() {
                        return Some("Ogg Vorbis floor 0 has no LSP codebooks".into());
                    }
                    for &b in &f.books {
                        match self.codebooks.get(b as usize) {
                            Some(book) if book.lookup_type != 0 && book.dimensions > 0 => {}
                            _ => {
                                return Some(format!(
                                    "Ogg Vorbis floor 0 book {b} has no VQ lookup"
                                ))
                            }
                        }
                    }
                }
            }
        }
        None
    }
}

// ------------------------------------------------------------------
// Floor 0 curve decode/synthesis (spec section 6)
// ------------------------------------------------------------------

/// Bark scale (spec section 6, errata-corrected parenthesis).
fn bark(x: f64) -> f64 {
    13.1 * (0.00074 * x).atan() + 2.24 * (0.0000000185 * x * x).atan() + 0.0001 * x
}

/// Floor-0 curve computation: LSP coefficients + amplitude ->
/// linear floor curve of length `n`, synthesized on a Bark
/// frequency axis and mapped to linear bins (spec section 6,
/// "curve computation"). Bins sharing a Bark map index share a
/// value. The exponent is clamped so a pathological coefficient
/// set (p+q -> 0 at some omega) yields a large finite curve
/// instead of inf/NaN poisoning the IMDCT; real streams stay
/// far from the clamp.
pub fn floor0_curve(floor: &Floor0, amplitude: u32, coefficients: &[f32], n: usize) -> Vec<f32> {
    let order = floor.order as usize;
    let bark_size = floor.bark_map_size.max(1) as f64;
    let rate = floor.rate as f64;
    let denom_bark = bark(0.5 * rate);
    let amp_scale = amplitude as f64 * floor.amplitude_offset as f64
        / ((1u64 << floor.amplitude_bits.min(32)) - 1) as f64;
    let mut out = vec![0.0f32; n];
    let mut last_map: Option<i64> = None;
    let mut value = 0.0f64;
    for i in 0..n {
        let map = ((bark(rate * i as f64 / (2.0 * n as f64)) * bark_size / denom_bark).floor()
            as i64)
            .min(floor.bark_map_size as i64 - 1);
        if last_map == Some(map) {
            out[i] = value as f32;
            continue;
        }
        last_map = Some(map);
        let omega = std::f64::consts::PI * map as f64 / bark_size;
        let cos_w = omega.cos();
        let coeff = |idx: usize| -> f64 { coefficients.get(idx).copied().unwrap_or(0.0) as f64 };
        let (mut p, mut q);
        if order % 2 == 1 {
            p = 1.0 - cos_w * cos_w;
            for j in 0..order.saturating_sub(1) / 2 {
                let d = coeff(2 * j + 1).cos() - cos_w;
                p *= 4.0 * d * d;
            }
            q = 0.25;
            for j in 0..(order + 1) / 2 {
                let d = coeff(2 * j).cos() - cos_w;
                q *= 4.0 * d * d;
            }
        } else {
            p = (1.0 - cos_w) / 2.0;
            q = (1.0 + cos_w) / 2.0;
            for j in 0..order / 2 {
                let d = coeff(2 * j + 1).cos() - cos_w;
                p *= 4.0 * d * d;
                let d = coeff(2 * j).cos() - cos_w;
                q *= 4.0 * d * d;
            }
        }
        let denom = (p + q).sqrt();
        let exponent = if denom > 0.0 {
            0.11512925 * (amp_scale / denom - floor.amplitude_offset as f64)
        } else {
            80.0
        };
        value = exponent.clamp(-80.0, 80.0).exp();
        out[i] = value as f32;
    }
    out
}

/// Decode one channel's floor-0 curve of length `n`.
/// `Ok(None)` = amplitude zero (channel unused/silent), which
/// per spec is also the result of an end-of-packet condition
/// during floor decode.
fn decode_floor0(
    setup: &VorbisSetup,
    floor: &Floor0,
    n: usize,
    r: &mut BitReader<'_>,
) -> DecodeResult<Option<Vec<f32>>> {
    let Some(amplitude) = r.read(floor.amplitude_bits) else {
        return Ok(None);
    };
    if amplitude == 0 {
        return Ok(None);
    }
    let Some(booknumber) = r.read(ilog(floor.books.len() as u32)) else {
        return Ok(None);
    };
    let Some(&book_idx) = floor.books.get(booknumber as usize) else {
        return Err(DecodeError::Invalid(format!(
            "floor 0 booknumber {booknumber} out of range"
        )));
    };
    let book = setup
        .codebooks
        .get(book_idx as usize)
        .ok_or_else(|| DecodeError::Invalid(format!("floor 0 book {book_idx} out of range")))?;
    // Read VQ vectors until `order` coefficients are filled.
    // Each vector's scalars are offset by the previous vector's
    // last scalar (spec steps 6-11; `last` carries across
    // vectors, it is not reset).
    let mut coefficients: Vec<f32> = Vec::with_capacity(floor.order as usize);
    let mut last = 0.0f32;
    while (coefficients.len() as u32) < floor.order {
        let entry = match book.decode_scalar(r) {
            Ok(e) => e,
            Err(_) => return Ok(None), // end-of-packet: unused
        };
        let Some(mut vector) = book.vector(entry) else {
            return Err(DecodeError::Invalid(format!(
                "floor 0 book {book_idx} entry {entry} has no VQ vector"
            )));
        };
        for v in vector.iter_mut() {
            *v += last;
        }
        if let Some(&tail) = vector.last() {
            last = tail;
        }
        coefficients.extend_from_slice(&vector);
    }
    coefficients.truncate(floor.order as usize);
    Ok(Some(floor0_curve(floor, amplitude, &coefficients, n)))
}

// ------------------------------------------------------------------
// Floor 1 curve decode/render (spec §7.2.3 / §7.2.4)
// ------------------------------------------------------------------

/// `render_point`: linear interpolation, truncated toward `y0`.
fn render_point(x0: u32, y0: i32, x1: u32, y1: i32, x: u32) -> i32 {
    let dy = y1 - y0;
    let adx = (x1 - x0) as i32;
    if adx == 0 {
        return y0;
    }
    let err = dy.abs() * (x - x0) as i32;
    let off = err / adx;
    if dy < 0 {
        y0 - off
    } else {
        y0 + off
    }
}

/// `render_line`: Bresenham line into `y[x0..x1]`, clipped to the
/// vector length. Endpoint `x1` is written by the next segment.
fn render_line(x0: u32, y0: i32, x1: u32, y1: i32, y: &mut [i32]) {
    if x1 <= x0 {
        if (x0 as usize) < y.len() {
            y[x0 as usize] = y0;
        }
        return;
    }
    let dy = y1 - y0;
    let adx = (x1 - x0) as i32;
    let ady = dy.abs();
    let base = dy / adx; // truncates toward zero, per spec
    let sy = if dy < 0 { base - 1 } else { base + 1 };
    let ady_base = ady - base.abs() * adx;
    let mut err = 0i32;
    let mut value = y0;
    if (x0 as usize) < y.len() {
        y[x0 as usize] = value;
    }
    // x1 can be 32768 (range_bits 15) while the curve is
    // at most 4096 long; never iterate past the output.
    for x in x0 + 1..x1.min(y.len() as u32) {
        err += ady_base;
        if err >= adx {
            err -= adx;
            value += sy;
        } else {
            value += base;
        }
        if (x as usize) < y.len() {
            y[x as usize] = value;
        }
    }
}

/// Floor-1 inverse dB (spec §7.2.4 static table, closed form):
/// Y = 255 is 0 dB and the table spans 140 dB over 256 steps,
/// so one Y unit is 140/256 dB. Table endpoints check:
/// inverse_db(0) = 1.065e-7, inverse_db(255) = 1.
pub fn floor1_inverse_db(y: i32) -> f32 {
    ((y - 255) as f32 * (0.115_129_25 * 140.0 / 256.0)).exp()
}

/// Decode one channel's floor-1 curve of length `n` (half the
/// block size). `Ok(None)` = zero floor (channel is silent and
/// its residue is marked do-not-decode, subject to coupling).
fn decode_floor1(
    setup: &VorbisSetup,
    floor: &Floor1,
    n: usize,
    r: &mut BitReader<'_>,
) -> DecodeResult<Option<Vec<f32>>> {
    if !r.flag()? {
        return Ok(None);
    }
    let range = [256i32, 128, 86, 64][(floor.multiplier - 1) as usize];
    let y_bits = ilog((range - 1) as u32);
    let count = floor.x_list.len();
    let mut amplitude = vec![0i32; count];
    amplitude[0] = r.need(y_bits)? as i32;
    if count > 1 {
        amplitude[1] = r.need(y_bits)? as i32;
    }
    let mut offset = 2usize;
    for &class in &floor.partition_classes {
        let class = class as usize;
        let cdim = floor.class_dimensions[class] as usize;
        let cbits = floor.class_subclasses[class];
        let mut cval = 0u32;
        if cbits > 0 {
            let master = floor.class_masterbooks[class].ok_or_else(|| {
                DecodeError::Invalid("floor 1 class has subclasses but no masterbook".into())
            })?;
            cval = setup.codebooks[master as usize].decode_scalar(r)?;
        }
        for _ in 0..cdim {
            let book = floor.subclass_books[class][(cval & ((1u32 << cbits) - 1)) as usize];
            cval >>= cbits;
            amplitude[offset] = match book {
                Some(b) => setup.codebooks[b as usize].decode_scalar(r)? as i32,
                None => 0,
            };
            offset += 1;
        }
    }

    // Predicted-amplitude unwrapping (spec §7.2.3 step 2).
    let mut step2 = vec![false; count];
    if count > 0 {
        step2[0] = true;
    }
    if count > 1 {
        step2[1] = true;
    }
    for i in 2..count {
        // Low/high neighbors: previous points bracketing X[i].
        let mut low = 0usize;
        let mut high = 1usize;
        for j in 0..i {
            if floor.x_list[j] < floor.x_list[i] && floor.x_list[j] >= floor.x_list[low] {
                low = j;
            }
            if floor.x_list[j] > floor.x_list[i] && floor.x_list[j] <= floor.x_list[high] {
                high = j;
            }
        }
        let predicted = render_point(
            floor.x_list[low],
            amplitude[low],
            floor.x_list[high],
            amplitude[high],
            floor.x_list[i],
        );
        let val = amplitude[i];
        let highroom = range - predicted;
        let lowroom = predicted;
        let room = if lowroom < highroom {
            lowroom * 2
        } else {
            highroom * 2
        };
        if val != 0 {
            step2[low] = true;
            step2[high] = true;
            step2[i] = true;
            amplitude[i] = if val >= room {
                if lowroom < highroom {
                    val - lowroom + predicted
                } else {
                    predicted - val + highroom - 1
                }
            } else if val & 1 != 0 {
                predicted - (val + 1) / 2
            } else {
                predicted + val / 2
            };
        } else {
            amplitude[i] = predicted;
        }
    }

    // Sort by X and render the curve (spec §7.2.4).
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by_key(|&i| floor.x_list[i]);
    let mut curve_y = vec![0i32; n];
    let multiplier = floor.multiplier as i32;
    let mut lx = 0u32;
    let mut ly = amplitude[order[0]] * multiplier;
    for &i in order.iter().skip(1) {
        if step2[i] {
            render_line(
                lx,
                ly,
                floor.x_list[i],
                amplitude[i] * multiplier,
                &mut curve_y,
            );
            lx = floor.x_list[i];
            ly = amplitude[i] * multiplier;
        }
    }
    if (lx as usize) < n {
        render_line(lx, ly, n as u32, ly, &mut curve_y);
    }
    Ok(Some(
        curve_y.iter().map(|&y| floor1_inverse_db(y)).collect(),
    ))
}

// ------------------------------------------------------------------
// Residue decode (spec §8.6)
// ------------------------------------------------------------------

fn decode_residue_partition(
    setup: &VorbisSetup,
    residue_type: u32,
    book_number: u8,
    vector: &mut [f32],
    offset: usize,
    partition_size: usize,
    r: &mut BitReader<'_>,
) -> DecodeResult<()> {
    let book = &setup.codebooks[book_number as usize];
    let dim = book.dimensions as usize;
    if dim == 0 {
        return Err(DecodeError::Invalid(
            "residue codebook has zero dimensions".into(),
        ));
    }
    match residue_type {
        0 => {
            let step = partition_size / dim;
            for i in 0..step {
                let entry = book.decode_scalar(r)?;
                let values = book.vector(entry).ok_or_else(|| {
                    DecodeError::Invalid("residue codebook has no VQ lookup".into())
                })?;
                for (j, &v) in values.iter().enumerate() {
                    let at = offset + i + j * step;
                    if at < vector.len() {
                        vector[at] += v;
                    }
                }
            }
        }
        _ => {
            // Types 1 and 2 share the sequential layout; type 2's
            // vector is the channels interleaved by the caller.
            let mut i = 0usize;
            while i < partition_size {
                let entry = book.decode_scalar(r)?;
                let values = book.vector(entry).ok_or_else(|| {
                    DecodeError::Invalid("residue codebook has no VQ lookup".into())
                })?;
                for (j, &v) in values.iter().enumerate() {
                    let at = offset + i + j;
                    if at < vector.len() {
                        vector[at] += v;
                    }
                }
                i += dim;
            }
        }
    }
    Ok(())
}

/// Decode residue for the channels of one submap into
/// `vectors[ch]` (each length `n`). `do_not_decode[ch]` channels
/// are skipped (zero floor), except residue type 2 which decodes
/// one interleaved vector unless every channel is skipped.
fn decode_residue(
    setup: &VorbisSetup,
    residue: &Residue,
    vectors: &mut [Vec<f32>],
    channels: &[usize],
    do_not_decode: &[bool],
    n: usize,
    r: &mut BitReader<'_>,
) -> DecodeResult<()> {
    let ch_count = channels.len();
    if residue.residue_type == 2 {
        if channels.iter().all(|&ch| do_not_decode[ch]) {
            return Ok(());
        }
        let mut interleaved = vec![0.0f32; n * ch_count];
        decode_residue_inner(
            setup,
            residue,
            &mut [&mut interleaved],
            &[false],
            n * ch_count,
            r,
        )?;
        for (i, &ch) in channels.iter().enumerate() {
            for frame in 0..n {
                vectors[ch][frame] = interleaved[frame * ch_count + i];
            }
        }
        return Ok(());
    }
    // Types 0/1: one vector per channel. Take the channel
    // vectors out temporarily to borrow them as slices.
    let mut taken: Vec<Vec<f32>> = channels
        .iter()
        .map(|&ch| std::mem::take(&mut vectors[ch]))
        .collect();
    let flags: Vec<bool> = channels.iter().map(|&ch| do_not_decode[ch]).collect();
    let mut slices: Vec<&mut [f32]> = taken.iter_mut().map(|v| v.as_mut_slice()).collect();
    let result = decode_residue_inner(setup, residue, &mut slices, &flags, n, r);
    drop(slices);
    for (i, &ch) in channels.iter().enumerate() {
        vectors[ch] = std::mem::take(&mut taken[i]);
    }
    result
}

fn decode_residue_inner(
    setup: &VorbisSetup,
    residue: &Residue,
    vectors: &mut [&mut [f32]],
    do_not_decode: &[bool],
    n: usize,
    r: &mut BitReader<'_>,
) -> DecodeResult<()> {
    let actual_size = (n as u32).min(residue.end).saturating_sub(residue.begin) as usize;
    if actual_size == 0 {
        return Ok(());
    }
    let partition_size = residue.partition_size as usize;
    let partitions_to_read = actual_size / partition_size;
    if partitions_to_read == 0 {
        return Ok(());
    }
    let classbook = &setup.codebooks[residue.classbook as usize];
    let classwords = classbook.dimensions as usize;
    if classwords == 0 {
        return Err(DecodeError::Invalid(
            "residue classbook has zero dimensions".into(),
        ));
    }
    let ch_count = vectors.len();
    let mut classifications = vec![vec![0u32; partitions_to_read + classwords]; ch_count];

    for pass in 0..8usize {
        let mut partition_count = 0usize;
        while partition_count < partitions_to_read {
            if pass == 0 {
                for ch in 0..ch_count {
                    if do_not_decode[ch] {
                        continue;
                    }
                    let mut temp = classbook.decode_scalar(r)?;
                    for i in (0..classwords).rev() {
                        classifications[ch][partition_count + i] = temp % residue.classifications;
                        temp /= residue.classifications;
                    }
                }
            }
            for _ in 0..classwords {
                if partition_count >= partitions_to_read {
                    break;
                }
                for ch in 0..ch_count {
                    if do_not_decode[ch] {
                        continue;
                    }
                    let class = classifications[ch][partition_count] as usize;
                    if let Some(book) = residue.books[class][pass] {
                        let offset = residue.begin as usize + partition_count * partition_size;
                        // Split the borrow: decode into this channel.
                        let (left, right) = vectors.split_at_mut(ch);
                        let _ = left;
                        decode_residue_partition(
                            setup,
                            residue.residue_type,
                            book,
                            right[0],
                            offset,
                            partition_size,
                            r,
                        )?;
                    }
                }
                partition_count += 1;
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------
// Window + IMDCT (spec §1.3.2)
// ------------------------------------------------------------------

/// Vorbis window value at sample `i` of a block of length `n`.
/// `prev_long`/`next_long` describe the neighbouring blocks
/// (only meaningful for long blocks; short blocks always use
/// half-block slopes). `short` is the short block size.
pub fn vorbis_window(i: usize, n: usize, short: usize, prev_long: bool, next_long: bool) -> f32 {
    let (left_start, left_end, right_start, right_end) = if n > short {
        let left = if prev_long {
            (0, n / 2)
        } else {
            (n / 4 - short / 4, n / 4 + short / 4)
        };
        let right = if next_long {
            (n / 2, n)
        } else {
            (3 * n / 4 - short / 4, 3 * n / 4 + short / 4)
        };
        (left.0, left.1, right.0, right.1)
    } else {
        (0, n / 2, n / 2, n)
    };
    let slope = |pos: usize, start: usize, end: usize, rising: bool| -> f32 {
        let len = (end - start) as f64;
        let mut x = (pos - start) as f64 + 0.5;
        x /= len;
        if !rising {
            x = 1.0 - x;
        }
        let s = (std::f64::consts::FRAC_PI_2 * x).sin();
        (std::f64::consts::FRAC_PI_2 * s * s).sin() as f32
    };
    if i < left_start || i >= right_end {
        0.0
    } else if i < left_end {
        slope(i, left_start, left_end, true)
    } else if i < right_start {
        1.0
    } else {
        slope(i, right_start, right_end, false)
    }
}

/// Direct IMDCT kernel table for one block size:
/// `table[i * (n/2) + k] = cos((2π/n)(i + (n/2+1)/2)(k + 1/2))`.
/// The Vorbis IMDCT definition (spec §1.3.2) has no extra
/// scale factor; encoder spectrum values carry the scaling.
fn imdct_table(n: usize) -> Vec<f32> {
    let half = n / 2;
    let mut table = vec![0.0f32; n * half];
    for i in 0..n {
        for k in 0..half {
            let angle = (2.0 * std::f64::consts::PI / n as f64)
                * (i as f64 + (half as f64 + 1.0) / 2.0)
                * (k as f64 + 0.5);
            table[i * half + k] = angle.cos() as f32;
        }
    }
    table
}

// ------------------------------------------------------------------
// Packet synthesis + decoder
// ------------------------------------------------------------------

pub struct VorbisDecoder {
    setup: VorbisSetup,
    packets: Vec<Vec<u8>>,
    total_frames: Option<u64>,
    packet_index: usize,
    /// Previous windowed block per channel + its block size.
    prev_block: Option<(Vec<Vec<f32>>, u32)>,
    /// Interleaved PCM ready to hand out.
    queue: Vec<f32>,
    queue_offset: usize, // in samples
    position: u64,       // frames delivered
    frames_queued: u64,  // frames ever queued (for total trim)
    dropped_packets: usize,
    imdct_tables: HashMap<u32, Vec<f32>>,
}

impl VorbisDecoder {
    /// `audio_packets` excludes the three header packets.
    /// Returns `Unsupported` only for a degenerate floor-0
    /// configuration (see `synthesis_gap`).
    pub fn new(
        setup: VorbisSetup,
        audio_packets: Vec<Vec<u8>>,
        total_frames: Option<u64>,
    ) -> DecodeResult<Self> {
        if let Some(gap) = setup.synthesis_gap() {
            return Err(DecodeError::Unsupported(gap));
        }
        Ok(Self {
            setup,
            packets: audio_packets,
            total_frames,
            packet_index: 0,
            prev_block: None,
            queue: Vec::new(),
            queue_offset: 0,
            position: 0,
            frames_queued: 0,
            dropped_packets: 0,
            imdct_tables: HashMap::new(),
        })
    }

    pub fn setup(&self) -> &VorbisSetup {
        &self.setup
    }
    pub fn dropped_packets(&self) -> usize {
        self.dropped_packets
    }

    /// Decode one audio packet into interleaved PCM frames
    /// (empty for the priming first packet). Corrupt packets are
    /// dropped and counted, returning empty output.
    fn decode_next_packet(&mut self) -> Vec<f32> {
        if self.packet_index >= self.packets.len() {
            return Vec::new();
        }
        let packet = self.packets[self.packet_index].clone();
        self.packet_index += 1;
        match self.synthesize_packet(&packet) {
            Ok(pcm) => pcm,
            Err(_) => {
                self.dropped_packets += 1;
                Vec::new()
            }
        }
    }

    fn synthesize_packet(&mut self, packet: &[u8]) -> DecodeResult<Vec<f32>> {
        let setup = &self.setup;
        let mut r = BitReader::new(packet);
        if r.need(1)? != 0 {
            return Err(DecodeError::Invalid(
                "Vorbis audio packet has header packet type bit set".into(),
            ));
        }
        let mode_bits = ilog(setup.modes.len() as u32 - 1);
        let mode_number = r.need(mode_bits)? as usize;
        let mode = *setup.modes.get(mode_number).ok_or_else(|| {
            DecodeError::Invalid(format!("Vorbis mode {mode_number} out of range"))
        })?;
        let block_size = if mode.blockflag {
            setup.block_sizes[1]
        } else {
            setup.block_sizes[0]
        };
        let (prev_long, next_long) = if mode.blockflag {
            (r.flag()?, r.flag()?)
        } else {
            (false, false)
        };
        let mapping = &setup.mappings[mode.mapping as usize];
        let channels = setup.channels as usize;
        let n = (block_size / 2) as usize; // spectrum length

        // Floors per channel.
        let mut floors: Vec<Option<Vec<f32>>> = Vec::with_capacity(channels);
        let mut no_residue = vec![false; channels];
        for ch in 0..channels {
            let submap = mapping.submaps[mapping.mux[ch]];
            let floor = match &setup.floors[submap.floor as usize] {
                Floor::One(f) => decode_floor1(setup, f, n, &mut r)?,
                Floor::Zero(f) => decode_floor0(setup, f, n, &mut r)?,
            };
            no_residue[ch] = floor.is_none();
            floors.push(floor);
        }
        // Coupling: if either channel of a step has a floor, both
        // residues are decoded.
        for &(magnitude, angle) in &mapping.coupling {
            let both_silent = no_residue[magnitude] && no_residue[angle];
            no_residue[magnitude] = both_silent;
            no_residue[angle] = both_silent;
        }
        // Residues per submap.
        let mut vectors = vec![vec![0.0f32; n]; channels];
        for (submap_index, submap) in mapping.submaps.iter().enumerate() {
            let sub_channels: Vec<usize> = (0..channels)
                .filter(|&ch| mapping.mux[ch] == submap_index)
                .collect();
            if sub_channels.is_empty() {
                continue;
            }
            let residue = &setup.residues[submap.residue as usize];
            decode_residue(
                setup,
                residue,
                &mut vectors,
                &sub_channels,
                &no_residue,
                n,
                &mut r,
            )?;
        }
        // Inverse coupling, reverse step order.
        for &(magnitude, angle) in mapping.coupling.iter().rev() {
            for bin in 0..n {
                let m = vectors[magnitude][bin];
                let a = vectors[angle][bin];
                let (new_m, new_a) = if m > 0.0 {
                    if a > 0.0 {
                        (m, m - a)
                    } else {
                        (m + a, m)
                    }
                } else if a > 0.0 {
                    (m, m + a)
                } else {
                    (m - a, m)
                };
                vectors[magnitude][bin] = new_m;
                vectors[angle][bin] = new_a;
            }
        }
        // Dot product floor * residue -> spectrum.
        for ch in 0..channels {
            match &floors[ch] {
                Some(curve) => {
                    for bin in 0..n {
                        vectors[ch][bin] *= curve[bin];
                    }
                }
                None => vectors[ch].fill(0.0),
            }
        }

        // IMDCT + window per channel.
        let table = self
            .imdct_tables
            .entry(block_size)
            .or_insert_with(|| imdct_table(block_size as usize));
        let short = setup.block_sizes[0] as usize;
        let mut windowed: Vec<Vec<f32>> = Vec::with_capacity(channels);
        for ch in 0..channels {
            let spectrum = &vectors[ch];
            let mut block = vec![0.0f32; block_size as usize];
            for (i, slot) in block.iter_mut().enumerate() {
                let row = &table[i * n..(i + 1) * n];
                let mut sum = 0.0f32;
                for k in 0..n {
                    sum += spectrum[k] * row[k];
                }
                *slot = sum * vorbis_window(i, block_size as usize, short, prev_long, next_long);
            }
            windowed.push(block);
        }

        // Overlap-add with the previous block. Output spans from
        // the previous block's centre to this block's centre:
        // (prev_n + n) / 4 frames.
        let output = match self.prev_block.take() {
            None => Vec::new(), // priming packet
            Some((prev, prev_size)) => {
                let frames = ((prev_size + block_size) / 4) as usize;
                // This block's start relative to the output start
                // (previous centre); may be negative for
                // short->long transitions.
                let curr_offset = frames as i64 - block_size as i64 / 2;
                let mut out = vec![0.0f32; frames * channels];
                for frame in 0..frames {
                    for ch in 0..channels {
                        let mut sample = 0.0f32;
                        let prev_index = prev_size as usize / 2 + frame;
                        if prev_index < prev[ch].len() {
                            sample += prev[ch][prev_index];
                        }
                        let curr_index = frame as i64 - curr_offset;
                        if curr_index >= 0 && (curr_index as usize) < windowed[ch].len() {
                            sample += windowed[ch][curr_index as usize];
                        }
                        out[frame * channels + ch] = sample;
                    }
                }
                out
            }
        };
        self.prev_block = Some((windowed, block_size));
        Ok(output)
    }

    fn fill_queue(&mut self) {
        while self.queue_offset >= self.queue.len() && self.packet_index < self.packets.len() {
            self.queue.clear();
            self.queue_offset = 0;
            let mut pcm = self.decode_next_packet();
            // Trim to the granule total: the final packet's
            // overlap tail past the stream end is not audio.
            if let Some(total) = self.total_frames {
                let channels = self.setup.channels as usize;
                let frames = (pcm.len() / channels) as u64;
                let allowed = total.saturating_sub(self.frames_queued);
                if frames > allowed {
                    pcm.truncate(allowed as usize * channels);
                }
            }
            self.frames_queued += (pcm.len() / self.setup.channels as usize) as u64;
            for s in &mut pcm {
                *s = if s.is_finite() {
                    s.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
            }
            self.queue = pcm;
        }
    }

    fn reset(&mut self) {
        self.packet_index = 0;
        self.prev_block = None;
        self.queue.clear();
        self.queue_offset = 0;
        self.position = 0;
        self.frames_queued = 0;
        self.dropped_packets = 0;
    }
}

impl Decoder for VorbisDecoder {
    fn codec_name(&self) -> &'static str {
        "Ogg Vorbis"
    }
    fn format(&self) -> AudioFormat {
        self.setup.format()
    }
    fn total_frames(&self) -> Option<u64> {
        self.total_frames
    }
    fn position_frames(&self) -> u64 {
        self.position
    }
    fn seek_frame(&mut self, frame: u64) -> DecodeResult<()> {
        let target = match self.total_frames {
            Some(total) => frame.min(total),
            None => frame,
        };
        // Exact seek by re-decoding from the start and discarding
        // (documented O(position); see module docs).
        self.reset();
        let channels = self.setup.channels as usize;
        let mut scratch = Vec::new();
        while self.position < target {
            scratch.clear();
            let want = ((target - self.position) as usize).min(8192);
            let got = self.read_frames(&mut scratch, want)?;
            if got == 0 {
                break;
            }
            let _ = channels;
        }
        Ok(())
    }
    fn read_frames(&mut self, out: &mut Vec<f32>, max_frames: usize) -> DecodeResult<usize> {
        let channels = self.setup.channels as usize;
        let mut delivered = 0usize;
        while delivered < max_frames {
            self.fill_queue();
            let available = (self.queue.len() - self.queue_offset) / channels;
            if available == 0 {
                break;
            }
            let take = available.min(max_frames - delivered);
            let start = self.queue_offset;
            out.extend_from_slice(&self.queue[start..start + take * channels]);
            self.queue_offset += take * channels;
            delivered += take;
        }
        self.position += delivered as u64;
        Ok(delivered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ilog_and_float32_unpack() {
        assert_eq!(ilog(0), 0);
        assert_eq!(ilog(1), 1);
        assert_eq!(ilog(2), 2);
        assert_eq!(ilog(3), 2);
        assert_eq!(ilog(255), 8);
        assert_eq!(ilog(256), 9);
        // Encode 1.0: mantissa 2^20, exponent such that
        // 2^20 * 2^(e-788) = 1 -> e = 768.
        let x = (768u32 << 21) | (1 << 20);
        assert!((float32_unpack(x) - 1.0).abs() < 1e-6);
        assert!((float32_unpack(x | 0x8000_0000) + 1.0).abs() < 1e-6);
        assert_eq!(float32_unpack(0), 0.0);
    }

    #[test]
    fn codeword_assignment_matches_spec_example() {
        // Lengths [2,4,4,4,4,2,3,3] is the worked example in
        // spec §3.2.1; codewords (written MSB-first in the spec)
        // are 00, 0100, 0101, 0110, 0111, 10, 110, 111.
        let lengths = [2u8, 4, 4, 4, 4, 2, 3, 3];
        let (map, max_len) = Codebook::build_decode_map(&lengths).unwrap();
        assert_eq!(max_len, 4);
        // Stored bit-reversed for LSB-first reading.
        let expected: [(u8, u32, u32); 8] = [
            (2, 0b00, 0),
            (4, 0b0010, 1), // 0100 reversed
            (4, 0b1010, 2), // 0101 reversed
            (4, 0b0110, 3), // 0110 reversed
            (4, 0b1110, 4), // 0111 reversed
            (2, 0b01, 5),   // 10 reversed
            (3, 0b011, 6),  // 110 reversed
            (3, 0b111, 7),
        ];
        for (len, code, entry) in expected {
            assert_eq!(
                map.get(&(len, code)),
                Some(&entry),
                "len {len} code {code:b}"
            );
        }
        // Decoding the bitstream for entries [5, 0, 7] LSB-first:
        // 10 -> bits 0,1 ; 00 -> 0,0 ; 111 -> 1,1,1
        let book = Codebook {
            dimensions: 1,
            entries: 8,
            lengths: lengths.to_vec(),
            lookup_type: 0,
            minimum_value: 0.0,
            delta_value: 0.0,
            value_bits: 0,
            sequence_p: false,
            multiplicands: Vec::new(),
            lookup_values: 0,
            decode_map: map,
            max_len,
        };
        // Codewords are stored bit-reversed, so entry 5 ("10" in
        // the spec) arrives as stream bits 1,0; entry 7 as
        // 1,1,1; entry 0 as 0,0. Packed LSB-first:
        let byte = 0b0001_1101u8;
        let bytes = [byte];
        let mut r = BitReader::new(&bytes);
        assert_eq!(book.decode_scalar(&mut r).unwrap(), 5);
        assert_eq!(book.decode_scalar(&mut r).unwrap(), 7);
        assert_eq!(book.decode_scalar(&mut r).unwrap(), 0);
    }

    #[test]
    fn window_shape_and_overlap_power() {
        // Equal long blocks: w[i]^2 + w[i+n/2]^2 = 1 (Princen-
        // Bradley), the property overlap-add relies on.
        let n = 2048;
        for i in 0..n / 2 {
            let a = vorbis_window(i, n, 256, true, true);
            let b = vorbis_window(i + n / 2, n, 256, true, true);
            assert!((a * a + b * b - 1.0).abs() < 1e-5, "i {i}: {a} {b}");
        }
        // Long block with short neighbours: zero before the left
        // slope, plateau in the middle, zero after the right slope.
        assert_eq!(vorbis_window(0, n, 256, false, false), 0.0);
        assert_eq!(vorbis_window(n / 4 - 64 - 1, n, 256, false, false), 0.0);
        assert_eq!(vorbis_window(n / 2, n, 256, false, false), 1.0);
        assert_eq!(vorbis_window(n - 1, n, 256, false, false), 0.0);
        // Short block slopes span its halves.
        assert!(vorbis_window(0, 256, 256, false, false) < 0.01);
        assert!(vorbis_window(127, 256, 256, false, false) > 0.99);
    }

    #[test]
    fn floor1_inverse_db_endpoints() {
        assert!((floor1_inverse_db(255) - 1.0).abs() < 1e-6);
        // Spec table endpoints: [0] = 1.0649863e-07.
        assert!((floor1_inverse_db(0) - 1.064_986_3e-7).abs() < 1e-12);
        // 128 units down = 70 dB down.
        assert!((floor1_inverse_db(127) - 10f32.powf(-3.5)).abs() < 1e-6);
    }

    fn bare_codebook(dimensions: u32, entries: u32, lookup_type: u32) -> Codebook {
        Codebook {
            dimensions,
            entries,
            lengths: vec![1; entries as usize],
            lookup_type,
            minimum_value: 0.0,
            delta_value: 1.0,
            value_bits: 0,
            sequence_p: false,
            multiplicands: Vec::new(),
            lookup_values: 0,
            decode_map: HashMap::new(),
            max_len: 0,
        }
    }

    #[test]
    fn vq_lookup2_and_sequence() {
        // Lookup 2: entry 1 of dim 3 reads multiplicands[3..6].
        let mut book = bare_codebook(3, 2, 2);
        book.minimum_value = -1.0;
        book.delta_value = 0.5;
        book.multiplicands = vec![0, 2, 4, 1, 3, 5];
        assert_eq!(book.vector(1).unwrap(), vec![-0.5, 0.5, 1.5]);
        // Sequence flag accumulates each value into the next.
        book.sequence_p = true;
        assert_eq!(book.vector(1).unwrap(), vec![-0.5, 0.0, 1.5]);
        // Lookup 1: entry digits are least-significant first.
        let mut book = bare_codebook(2, 9, 1);
        book.lookup_values = 3;
        book.multiplicands = vec![10, 20, 30];
        // Entry 5 = digits (2, 1): [30, 20].
        assert_eq!(book.vector(5).unwrap(), vec![30.0, 20.0]);
        // Lookup 0 has no vector.
        assert!(bare_codebook(2, 4, 0).vector(0).is_none());
    }

    #[test]
    fn floor0_curve_matches_spec_formula() {
        // Expected values computed independently from the spec
        // section 6 curve-computation formula (Bark map, odd/even
        // p/q products, exp amplitude mapping).
        let floor = Floor0 {
            order: 4,
            rate: 44_100,
            bark_map_size: 128,
            amplitude_bits: 8,
            amplitude_offset: 20,
            books: vec![0],
        };
        let curve = floor0_curve(&floor, 200, &[0.4, 0.9, 1.6, 2.4], 16);
        let expected = [
            25.90905345f32,
            0.54890117,
            0.32662306,
            0.29904083,
            0.29002050,
            0.28692361,
            0.28650004,
            0.28670109,
            0.28709677,
            0.28758045,
            0.28790235,
            0.28819341,
            0.28832040,
            0.28852588,
            0.28860072,
            0.28865512,
        ];
        for (got, want) in curve.iter().zip(expected) {
            assert!(
                (got - want).abs() < 1e-5 * want.abs().max(1.0),
                "{got} vs {want}"
            );
        }
        // Odd order.
        let floor = Floor0 {
            order: 3,
            rate: 22_050,
            bark_map_size: 64,
            amplitude_bits: 6,
            amplitude_offset: 20,
            books: vec![0],
        };
        let curve = floor0_curve(&floor, 50, &[0.3, 0.9, 1.7], 8);
        let expected = [
            7424783.83472218f32,
            0.51698249,
            0.23290105,
            0.19352140,
            0.17999659,
            0.17522333,
            0.17233408,
            0.17131987,
        ];
        for (got, want) in curve.iter().zip(expected) {
            assert!(
                (got - want).abs() < 1e-4 * want.abs().max(1.0),
                "{got} vs {want}"
            );
        }
    }

    #[test]
    fn floor0_packet_decode_and_degenerate_gap() {
        // Dim-2 lookup-2 book: entry 0 = [0.4, 0.9], entry 1 =
        // [0.7, 1.5]; with the carried `last` offset the second
        // vector lands at [1.6, 2.4].
        let mut book = bare_codebook(2, 2, 2);
        book.delta_value = 0.1;
        book.multiplicands = vec![4, 9, 7, 15];
        book.lengths = vec![1, 1];
        let (map, max_len) = Codebook::build_decode_map(&book.lengths).unwrap();
        book.decode_map = map;
        book.max_len = max_len;
        let floor = Floor0 {
            order: 4,
            rate: 44_100,
            bark_map_size: 128,
            amplitude_bits: 8,
            amplitude_offset: 20,
            books: vec![0],
        };
        let setup = VorbisSetup {
            channels: 1,
            sample_rate: 44_100,
            block_sizes: [256, 2048],
            codebooks: vec![book],
            floors: vec![Floor::Zero(floor.clone())],
            residues: vec![Residue {
                residue_type: 1,
                begin: 0,
                end: 1024,
                partition_size: 32,
                classifications: 1,
                classbook: 0,
                books: vec![[None; 8]],
            }],
            mappings: vec![Mapping {
                submaps: vec![Submap {
                    floor: 0,
                    residue: 0,
                }],
                coupling: Vec::new(),
                mux: vec![0],
            }],
            modes: vec![Mode {
                blockflag: true,
                window_type: 0,
                transform_type: 0,
                mapping: 0,
            }],
        };
        assert_eq!(setup.synthesis_gap(), None);
        assert!(VorbisDecoder::new(setup.clone(), Vec::new(), None).is_ok());
        // Packet: amplitude 200 (8 bits), booknumber (ilog(1) =
        // 1 bit, value 0), then entry 0 (bit 0), entry 1 (bit 1).
        let bytes = [200u8, 0b100];
        let mut r = BitReader::new(&bytes);
        let curve = decode_floor0(&setup, &floor, 16, &mut r)
            .unwrap()
            .expect("nonzero amplitude yields a curve");
        let direct = floor0_curve(&floor, 200, &[0.4, 0.9, 1.6, 2.4], 16);
        for (got, want) in curve.iter().zip(direct) {
            assert!((got - want).abs() < 1e-6, "{got} vs {want}");
        }
        // Amplitude zero = silent channel; truncated = silent.
        let mut r = BitReader::new(&[0u8]);
        assert!(decode_floor0(&setup, &floor, 16, &mut r).unwrap().is_none());
        let mut r = BitReader::new(&[]);
        assert!(decode_floor0(&setup, &floor, 16, &mut r).unwrap().is_none());
        // Degenerate config (no books) still reports a gap.
        let mut bad = setup;
        if let Floor::Zero(f) = &mut bad.floors[0] {
            f.books.clear();
        }
        let gap = bad.synthesis_gap().expect("no books must report a gap");
        assert!(gap.contains("floor 0"), "{gap}");
    }

    #[test]
    fn corrupt_audio_packet_is_dropped_and_counted() {
        let data = include_bytes!("../tests/fixtures/tone-vorbis.ogg");
        let demux = crate::ogg::demux_ogg(data).unwrap();
        let setup = VorbisSetup::parse(&demux.packets[0].data, &demux.packets[2].data).unwrap();
        let mut audio: Vec<Vec<u8>> = demux.packets[3..].iter().map(|p| p.data.clone()).collect();
        // Replace a mid-stream packet with a header-type packet
        // (packet type bit set), which synthesis must reject.
        audio[5] = vec![0x01];
        let mut dec = VorbisDecoder::new(setup, audio, Some(11025)).unwrap();
        let mut pcm = Vec::new();
        loop {
            let n = dec.read_frames(&mut pcm, 4096).unwrap();
            if n == 0 {
                break;
            }
        }
        assert_eq!(dec.dropped_packets(), 1);
        // The stream still produces audio around the hole.
        assert!(pcm.len() / 2 > 9000, "frames {}", pcm.len() / 2);
        assert!(pcm.iter().any(|s| s.abs() > 0.05));
    }

    #[test]
    fn residue_type0_interleaves_partition() {
        // Dim-2 lookup-2 book, 4 entries of length 2.
        let mut book = bare_codebook(2, 4, 2);
        book.lengths = vec![2, 2, 2, 2];
        book.multiplicands = vec![1, 2, 3, 4, 5, 6, 7, 8];
        let (map, max_len) = Codebook::build_decode_map(&book.lengths).unwrap();
        book.decode_map = map;
        book.max_len = max_len;
        let setup = VorbisSetup {
            channels: 1,
            sample_rate: 44_100,
            block_sizes: [256, 2048],
            codebooks: vec![book],
            floors: Vec::new(),
            residues: Vec::new(),
            mappings: Vec::new(),
            modes: Vec::new(),
        };
        // Entries [0, 1]: entry 0 codeword bits 0,0; entry 1
        // codeword (stored bit-reversed) bits 0,1. Packed
        // LSB-first the second codeword's 1 lands at bit 3.
        let bytes = [0b0000_1000u8];
        let mut r = BitReader::new(&bytes);
        let mut vector = vec![0.0f32; 4];
        decode_residue_partition(&setup, 0, 0, &mut vector, 0, 4, &mut r).unwrap();
        // Type 0: step = 4/2 = 2, so [1,2] lands at 0,2 and
        // [3,4] at 1,3.
        assert_eq!(vector, vec![1.0, 3.0, 2.0, 4.0]);
    }

    #[test]
    fn render_line_interpolates() {
        let mut y = vec![0i32; 8];
        render_line(0, 0, 4, 8, &mut y);
        assert_eq!(&y[..4], &[0, 2, 4, 6]);
        let mut y = vec![0i32; 8];
        render_line(0, 8, 4, 0, &mut y);
        assert_eq!(&y[..4], &[8, 6, 4, 2]);
        // Clipping past the vector end does not panic.
        let mut y = vec![0i32; 3];
        render_line(0, 0, 100, 50, &mut y);
        assert_eq!(y[0], 0);
    }
}
