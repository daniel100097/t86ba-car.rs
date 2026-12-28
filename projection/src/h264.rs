//! Parses H.264 as far as a stateless decoder needs it: parameter sets, slice
//! headers and the bookkeeping of reference pictures.
//!
//! Head units ask phones for the baseline profile. Progressive I and P slices
//! are supported, with either entropy coding. Interlacing, B slices, weighted
//! prediction, scaling lists and slice groups are reported as errors.
use crate::{
    Result, bad,
    controls::{
        DECODE_IDR, DECODE_P, DPB_ACTIVE, DPB_LONG_TERM, DPB_VALID, DecodeParams, DpbEntry, FRAME,
        NO_REFERENCE, PPS_CABAC, PPS_CONSTRAINED_INTRA, PPS_DEBLOCKING_CONTROL,
        PPS_PIC_ORDER_PRESENT, PPS_REDUNDANT_PICTURES, PPS_TRANSFORM_8X8, Pps, Reference, SLICE_I,
        SLICE_P, SPS_DELTA_ALWAYS_ZERO, SPS_DIRECT_8X8, SPS_FRAMES_ONLY, SPS_GAPS_ALLOWED,
        SliceParams, Sps,
    },
    number,
};

/// Enough for any supported slice header.
const HEADER: usize = 1024;

/// Bit reader over a NAL unit without its emulation prevention bytes.
struct Bits {
    data: Vec<u8>,
    position: usize,
}

impl Bits {
    fn new(nal: &[u8]) -> Self {
        let mut data = Vec::with_capacity(nal.len().min(HEADER));
        let mut zeros = 0;
        for &byte in nal.iter().take(HEADER) {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            data.push(byte);
        }
        Self { data, position: 8 }
    }

    fn bits<T: TryFrom<u32>>(&mut self, count: u32) -> Result<T> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.position / 8);
            let byte = byte.ok_or_else(|| bad("truncated H.264 header"))?;
            value = value << 1 | u32::from(byte >> (7 - self.position % 8) & 1);
            self.position += 1;
        }
        value
            .try_into()
            .map_err(|_| bad("H.264 value out of range"))
    }

    fn flag(&mut self) -> Result<bool> {
        Ok(self.bits::<u8>(1)? == 1)
    }

    /// Unsigned Exp-Golomb code that must not exceed `max`.
    fn ue<T: TryFrom<u32>>(&mut self, max: u32) -> Result<T> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return Err(bad("invalid H.264 number"));
            }
        }
        let value = (1u64 << zeros) - 1 + u64::from(self.bits::<u32>(zeros)?);
        u32::try_from(value)
            .ok()
            .filter(|&v| v <= max)
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| bad("H.264 value out of range"))
    }

    /// Signed Exp-Golomb code within `min..=max`.
    fn se<T: TryFrom<i32> + Into<i32>>(&mut self, min: T, max: T) -> Result<T> {
        let code = i64::from(self.ue::<u32>(u32::MAX - 1)?);
        let value = if code % 2 == 1 {
            code / 2 + 1
        } else {
            -(code / 2)
        };
        i32::try_from(value)
            .ok()
            .filter(|v| (min.into()..=max.into()).contains(v))
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| bad("H.264 value out of range"))
    }

    /// Whether anything but the stop bit and zeros follows.
    fn more(&self) -> bool {
        let last = self.data.iter().rposition(|&b| b != 0);
        let end =
            last.and_then(|i| Some(i * 8 + 7 - number::index(self.data.get(i)?.trailing_zeros())));
        end.is_some_and(|end| self.position < end)
    }
}

/// Splits Annex B data at its start codes.
fn units(mut data: &[u8]) -> impl Iterator<Item = &[u8]> {
    fn code(data: &[u8]) -> Option<usize> {
        let mut i = 0;
        loop {
            match *data.get(i..)?.first_chunk()? {
                [0, 0, 1] => return Some(i),
                [_, _, last] if last > 1 => i += 3,
                _ => i += 1,
            }
        }
    }
    data = code(data).and_then(|i| data.get(i + 3..)).unwrap_or(&[]);
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let end = code(data).unwrap_or(data.len());
        let (mut unit, rest) = data.split_at(end);
        data = rest.get(3..).unwrap_or(&[]);
        while let [head @ .., 0] = unit {
            unit = head;
        }
        Some(unit)
    })
}

/// Also returns the picture size after cropping.
fn sps(nal: &[u8]) -> Result<(Sps, (u32, u32))> {
    let mut b = Bits::new(nal);
    let profile_idc = b.bits(8)?;
    // The first constraint flag is the top bit here and the lowest in V4L2.
    let constraint_set_flags = b.bits::<u8>(8)?.reverse_bits() & 0x3f;
    let level_idc = b.bits(8)?;
    let id = b.ue(31)?;
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128
    ) {
        let chroma: u8 = b.ue(3)?;
        if chroma != 1 || b.ue::<u8>(6)? != 0 || b.ue::<u8>(6)? != 0 || b.flag()? {
            return Err(bad("only 8 bit 4:2:0 video is supported"));
        }
        if b.flag()? {
            return Err(bad("scaling lists are not supported"));
        }
    }
    let mut sps = Sps {
        profile_idc,
        constraint_set_flags,
        level_idc,
        id,
        chroma_format_idc: 1,
        bit_depth_luma_minus8: 0,
        bit_depth_chroma_minus8: 0,
        log2_max_frame_num_minus4: b.ue(12)?,
        pic_order_cnt_type: b.ue(2)?,
        log2_max_pic_order_cnt_lsb_minus4: 0,
        max_num_ref_frames: 0,
        num_ref_frames_in_pic_order_cnt_cycle: 0,
        offset_for_ref_frame: [0; 255],
        offset_for_non_ref_pic: 0,
        offset_for_top_to_bottom_field: 0,
        pic_width_in_mbs_minus1: 0,
        pic_height_in_map_units_minus1: 0,
        flags: SPS_FRAMES_ONLY,
    };
    let any = (-i32::MAX, i32::MAX);
    match sps.pic_order_cnt_type {
        0 => sps.log2_max_pic_order_cnt_lsb_minus4 = b.ue(12)?,
        1 => {
            if b.flag()? {
                sps.flags |= SPS_DELTA_ALWAYS_ZERO;
            }
            sps.offset_for_non_ref_pic = b.se(any.0, any.1)?;
            sps.offset_for_top_to_bottom_field = b.se(any.0, any.1)?;
            let count = b.ue(255)?;
            sps.num_ref_frames_in_pic_order_cnt_cycle = count;
            for offset in sps.offset_for_ref_frame.iter_mut().take(count.into()) {
                *offset = b.se(any.0, any.1)?;
            }
        }
        _ => {}
    }
    sps.max_num_ref_frames = b.ue(16)?;
    if b.flag()? {
        sps.flags |= SPS_GAPS_ALLOWED;
    }
    // Up to 1920x1088, the largest landscape size below 4K that phones offer.
    sps.pic_width_in_mbs_minus1 = b.ue(119)?;
    sps.pic_height_in_map_units_minus1 = b.ue(67)?;
    if !b.flag()? {
        return Err(bad("interlaced video is not supported"));
    }
    if b.flag()? {
        sps.flags |= SPS_DIRECT_8X8;
    }
    let mut width = (u32::from(sps.pic_width_in_mbs_minus1) + 1) * 16;
    let mut height = (u32::from(sps.pic_height_in_map_units_minus1) + 1) * 16;
    if b.flag()? {
        // In units of two pixels. Encoders only pad at the right and bottom.
        let mut crop = || Ok::<_, std::io::Error>(b.ue::<u32>(1920)? * 2);
        let (x, y) = (crop()? + crop()?, crop()? + crop()?);
        if x >= width || y >= height {
            return Err(bad("invalid H.264 cropping"));
        }
        width -= x;
        height -= y;
    }
    Ok((sps, (width, height)))
}

fn pps(nal: &[u8]) -> Result<Pps> {
    let mut b = Bits::new(nal);
    let mut pps = Pps {
        id: b.ue(255)?,
        sps_id: b.ue(31)?,
        ..Pps::default()
    };
    let mut flag = |b: &mut Bits, value| -> Result<()> {
        if b.flag()? {
            pps.flags |= value;
        }
        Ok(())
    };
    flag(&mut b, PPS_CABAC)?;
    flag(&mut b, PPS_PIC_ORDER_PRESENT)?;
    if b.ue::<u8>(7)? != 0 {
        return Err(bad("slice groups are not supported"));
    }
    pps.num_ref_idx_l0_default_active_minus1 = b.ue(31)?;
    pps.num_ref_idx_l1_default_active_minus1 = b.ue(31)?;
    if b.flag()? {
        return Err(bad("weighted prediction is not supported"));
    }
    pps.weighted_bipred_idc = b.bits(2)?;
    pps.pic_init_qp_minus26 = b.se(-26, 25)?;
    pps.pic_init_qs_minus26 = b.se(-26, 25)?;
    pps.chroma_qp_index_offset = b.se(-12, 12)?;
    pps.second_chroma_qp_index_offset = pps.chroma_qp_index_offset;
    let mut flag = |b: &mut Bits, value| -> Result<()> {
        if b.flag()? {
            pps.flags |= value;
        }
        Ok(())
    };
    flag(&mut b, PPS_DEBLOCKING_CONTROL)?;
    flag(&mut b, PPS_CONSTRAINED_INTRA)?;
    flag(&mut b, PPS_REDUNDANT_PICTURES)?;
    if b.more() {
        flag(&mut b, PPS_TRANSFORM_8X8)?;
        if b.flag()? {
            return Err(bad("scaling lists are not supported"));
        }
        pps.second_chroma_qp_index_offset = b.se(-12, 12)?;
    }
    Ok(pps)
}

/// How a decoded picture changes the set of references (8.2.5).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Marking {
    /// Drop the short-term picture this many numbers back.
    Unused(i32),
    UnusedLongTerm(i32),
    /// Turn a short-term picture into the long-term picture with an index.
    LongTerm(i32, i32),
    /// Drop long-term pictures from this index on.
    Limit(i32),
    Reset,
    /// Keep the current picture as a long-term one.
    Current(i32),
}

struct Header {
    pps: u8,
    params: SliceParams,
    idr: bool,
    reference: bool,
    frame_num: i32,
    decode: DecodeParams,
    /// (operation, value) pairs that reorder the reference list.
    reorder: Vec<(u32, i32)>,
    /// None selects the sliding window.
    marking: Option<Vec<Marking>>,
    long_term: bool,
}

fn markings(b: &mut Bits) -> Result<Vec<Marking>> {
    let mut list = Vec::new();
    loop {
        list.push(match b.ue::<u8>(6)? {
            0 => return Ok(list),
            1 => Marking::Unused(b.ue::<i32>(65535)? + 1),
            2 => Marking::UnusedLongTerm(b.ue(31)?),
            3 => Marking::LongTerm(b.ue::<i32>(65535)? + 1, b.ue(15)?),
            4 => Marking::Limit(b.ue(16)?),
            5 => Marking::Reset,
            _ => Marking::Current(b.ue(15)?),
        });
        if list.len() > 64 {
            return Err(bad("too many reference markings"));
        }
    }
}

#[expect(clippy::too_many_lines, reason = "in the order of the standard")]
fn header(nal: &[u8], sets: &Sets) -> Result<Header> {
    let first = nal.first().copied().unwrap_or(0);
    let idr = first & 31 == 5;
    let nal_ref_idc = first >> 5 & 3;
    let mut b = Bits::new(nal);
    let first_mb_in_slice = b.ue(120 * 68 - 1)?;
    let slice_type = match b.ue::<u8>(9)? % 5 {
        0 => SLICE_P,
        2 => SLICE_I,
        _ => return Err(bad("only I and P slices are supported")),
    };
    let id = b.ue(255)?;
    let (sps, pps) = sets.active(id)?;
    let has = |flag| pps.flags & flag != 0;

    let mut decode = DecodeParams {
        nal_ref_idc: nal_ref_idc.into(),
        flags: if idr { DECODE_IDR } else { 0 } | if slice_type == SLICE_P { DECODE_P } else { 0 },
        ..DecodeParams::default()
    };
    decode.frame_num = b.bits(u32::from(sps.log2_max_frame_num_minus4) + 4)?;
    if idr {
        decode.idr_pic_id = b.ue(65535)?;
    }
    let start = b.position;
    let any = (-i32::MAX, i32::MAX);
    match sps.pic_order_cnt_type {
        0 => {
            let size = u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4;
            decode.pic_order_cnt_lsb = b.bits(size)?;
            if has(PPS_PIC_ORDER_PRESENT) {
                decode.delta_pic_order_cnt_bottom = b.se(any.0, any.1)?;
            }
        }
        1 if sps.flags & SPS_DELTA_ALWAYS_ZERO == 0 => {
            decode.delta_pic_order_cnt0 = b.se(any.0, any.1)?;
            if has(PPS_PIC_ORDER_PRESENT) {
                decode.delta_pic_order_cnt1 = b.se(any.0, any.1)?;
            }
        }
        _ => {}
    }
    decode.pic_order_cnt_bit_size = number::size(b.position - start);
    let redundant_pic_cnt = if has(PPS_REDUNDANT_PICTURES) {
        b.ue(127)?
    } else {
        0
    };

    let mut active = pps.num_ref_idx_l0_default_active_minus1;
    let mut reorder = Vec::new();
    if slice_type == SLICE_P {
        if b.flag()? {
            active = b.ue(31)?;
        }
        if active > 15 {
            return Err(bad("too many reference pictures"));
        }
        if b.flag()? {
            loop {
                let operation = b.ue(3)?;
                if operation == 3 {
                    break;
                }
                if reorder.len() > usize::from(active) {
                    return Err(bad("too many reference changes"));
                }
                reorder.push((operation, b.ue(1 << 17)?));
            }
        }
    }

    let start = b.position;
    let mut marking = None;
    let mut long_term = false;
    if nal_ref_idc != 0 {
        if idr {
            b.flag()?; // whether earlier pictures may be skipped on screen
            long_term = b.flag()?;
        } else if b.flag()? {
            marking = Some(markings(&mut b)?);
        }
    }
    decode.dec_ref_pic_marking_bit_size = number::size(b.position - start);

    let cabac_init_idc = if has(PPS_CABAC) && slice_type != SLICE_I {
        b.ue(2)?
    } else {
        0
    };
    let slice_qp_delta = b.se(-51, 51)?;
    let (mut disable, mut alpha, mut beta) = (0, 0, 0);
    if has(PPS_DEBLOCKING_CONTROL) {
        disable = b.ue(2)?;
        if disable != 1 {
            alpha = b.se(-6, 6)?;
            beta = b.se(-6, 6)?;
        }
    }
    Ok(Header {
        pps: id,
        params: SliceParams {
            header_bit_size: number::size(b.position),
            first_mb_in_slice,
            slice_type,
            colour_plane_id: 0,
            redundant_pic_cnt,
            cabac_init_idc,
            slice_qp_delta,
            slice_qs_delta: 0,
            disable_deblocking_filter_idc: disable,
            slice_alpha_c0_offset_div2: alpha,
            slice_beta_offset_div2: beta,
            num_ref_idx_l0_active_minus1: if slice_type == SLICE_P { active } else { 0 },
            num_ref_idx_l1_active_minus1: 0,
            reserved: 0,
            ref_pic_list0: [NO_REFERENCE; 32],
            ref_pic_list1: [NO_REFERENCE; 32],
            flags: 0,
        },
        idr,
        reference: nal_ref_idc != 0,
        frame_num: decode.frame_num.into(),
        decode,
        reorder,
        marking,
        long_term,
    })
}

#[derive(Default)]
struct Sets {
    sps: Vec<(Sps, (u32, u32))>,
    pps: Vec<Pps>,
}

impl Sets {
    fn active(&self, pps: u8) -> Result<(&Sps, &Pps)> {
        let missing = || bad("missing H.264 parameter set");
        let pps = self.pps.iter().find(|p| p.id == pps).ok_or_else(missing)?;
        let sps = self.sps.iter().find(|s| s.0.id == pps.sps_id);
        Ok((&sps.ok_or_else(missing)?.0, pps))
    }
}

/// A picture kept for prediction.
#[derive(Clone, Debug)]
struct Kept {
    time: u64,
    frame_num: i32,
    /// `frame_num` relative to the current picture, for short-term pictures.
    number: i32,
    long_term: Option<i32>,
    order: (i32, i32),
}

pub struct Slice<'a> {
    /// The NAL unit without a start code.
    pub data: &'a [u8],
    pub params: SliceParams,
}

pub struct Picture<'a> {
    pub sps: Sps,
    pub pps: Pps,
    pub decode: DecodeParams,
    pub slices: Vec<Slice<'a>>,
    /// Visible size in pixels.
    pub size: (u32, u32),
}

#[derive(Default)]
pub struct Parser {
    sets: Sets,
    kept: Vec<Kept>,
    /// From the previous picture, to extend the wrapped counters in headers.
    order_msb: i32,
    order_lsb: i32,
    frame_num: i32,
    frame_offset: i32,
}

impl Parser {
    /// Parses one access unit, whose picture will be known as `time`. Returns
    /// None if it only has parameter sets.
    pub fn parse<'a>(&mut self, data: &'a [u8], time: u64) -> Result<Option<Picture<'a>>> {
        let mut picture: Option<(Header, Picture<'a>)> = None;
        for nal in units(data) {
            match nal.first().map(|b| b & 31) {
                Some(7) => {
                    let new = sps(nal)?;
                    self.sets.sps.retain(|s| s.0.id != new.0.id);
                    self.sets.sps.push(new);
                }
                Some(8) => {
                    let new = pps(nal)?;
                    self.sets.pps.retain(|p| p.id != new.id);
                    self.sets.pps.push(new);
                }
                Some(1 | 5) => {
                    let mut header = header(nal, &self.sets)?;
                    if header.params.redundant_pic_cnt != 0 {
                        continue;
                    }
                    if let Some((first, picture)) = &mut picture {
                        if (first.pps, first.frame_num, first.idr)
                            != (header.pps, header.frame_num, header.idr)
                            || header.params.first_mb_in_slice == 0
                        {
                            return Err(bad("more than one picture in a message"));
                        }
                        self.references(&mut header, &picture.decode)?;
                        picture.decode.flags |= header.decode.flags;
                        picture.slices.push(Slice {
                            data: nal,
                            params: header.params,
                        });
                        continue;
                    }
                    let decode = self.begin(&header)?;
                    self.references(&mut header, &decode)?;
                    let (sps, pps) = self.sets.active(header.pps)?;
                    let size = self.sets.sps.iter().find(|s| s.0.id == sps.id);
                    let new = Picture {
                        sps: *sps,
                        pps: *pps,
                        decode,
                        slices: vec![Slice {
                            data: nal,
                            params: header.params,
                        }],
                        size: size.map_or_default(|s| s.1),
                    };
                    picture = Some((header, new));
                }
                Some(2..=4) => return Err(bad("data partitioning is not supported")),
                _ => {}
            }
        }
        let Some((header, picture)) = picture else {
            return Ok(None);
        };
        self.finish(&header, &picture, time);
        Ok(Some(picture))
    }

    /// Pictures that later ones may still refer to.
    pub fn kept(&self) -> impl Iterator<Item = u64> + '_ {
        self.kept.iter().map(|k| k.time)
    }

    /// Forgets everything but the parameter sets, for a new stream.
    pub fn reset(&mut self) {
        self.kept.clear();
    }

    /// Works out the picture's order and describes all references.
    fn begin(&mut self, header: &Header) -> Result<DecodeParams> {
        if header.idr {
            self.kept.clear();
        }
        let (sps, _) = self.sets.active(header.pps)?;
        let sps = *sps;
        let max = 1 << (u32::from(sps.log2_max_frame_num_minus4) + 4);
        let current = header.frame_num;
        for kept in &mut self.kept {
            kept.number = if kept.frame_num > current {
                kept.frame_num - max
            } else {
                kept.frame_num
            };
        }
        let mut decode = header.decode;
        let (top, bottom) = self.order(&sps, header, max);
        decode.top_field_order_cnt = top;
        decode.bottom_field_order_cnt = bottom;
        for (entry, kept) in decode.dpb.iter_mut().zip(&self.kept) {
            *entry = DpbEntry {
                reference_ts: kept.time,
                pic_num: kept.long_term.unwrap_or(kept.number).cast_unsigned(),
                frame_num: u16::try_from(kept.long_term.unwrap_or(kept.frame_num)).unwrap_or(0),
                fields: FRAME,
                reserved: [0; 5],
                top_field_order_cnt: kept.order.0,
                bottom_field_order_cnt: kept.order.1,
                flags: DPB_VALID | DPB_ACTIVE | kept.long_term.map_or(0, |_| DPB_LONG_TERM),
            };
        }
        Ok(decode)
    }

    /// Picture order count, 8.2.1. The result is only a hint for baseline
    /// streams, so overflow in hostile ones may wrap.
    fn order(&mut self, sps: &Sps, header: &Header, max: i32) -> (i32, i32) {
        let decode = &header.decode;
        if sps.pic_order_cnt_type == 0 {
            if header.idr {
                (self.order_msb, self.order_lsb) = (0, 0);
            }
            let max = 1i32 << (sps.log2_max_pic_order_cnt_lsb_minus4 + 4);
            let lsb = i32::from(decode.pic_order_cnt_lsb);
            let mut msb = self.order_msb;
            if lsb < self.order_lsb && self.order_lsb - lsb >= max / 2 {
                msb = msb.wrapping_add(max);
            } else if lsb > self.order_lsb && lsb - self.order_lsb > max / 2 {
                msb = msb.wrapping_sub(max);
            }
            if header.reference {
                (self.order_msb, self.order_lsb) = (msb, lsb);
            }
            let top = msb.wrapping_add(lsb);
            return (top, top.wrapping_add(decode.delta_pic_order_cnt_bottom));
        }
        let current = header.frame_num;
        if header.idr {
            self.frame_offset = 0;
        } else if self.frame_num > current {
            self.frame_offset = self.frame_offset.wrapping_add(max);
        }
        let mut number = self.frame_offset.wrapping_add(current);
        if sps.pic_order_cnt_type == 2 {
            let order = number.wrapping_mul(2);
            let order = order.wrapping_sub(i32::from(!header.reference));
            return (order, order);
        }
        let cycle = i32::from(sps.num_ref_frames_in_pic_order_cnt_cycle);
        let offsets = || {
            sps.offset_for_ref_frame
                .iter()
                .take(sps.num_ref_frames_in_pic_order_cnt_cycle.into())
        };
        let sum = |i: &mut dyn Iterator<Item = &i32>| i.fold(0i32, |a, &b| a.wrapping_add(b));
        if cycle == 0 {
            number = 0;
        } else if !header.reference {
            number = number.wrapping_sub(1).max(0);
        }
        let mut order = if number > 0 {
            let (cycles, rest) = ((number - 1) / cycle, (number - 1) % cycle);
            sum(&mut offsets()).wrapping_mul(cycles).wrapping_add(sum(
                &mut offsets().take(usize::try_from(rest).unwrap_or(0) + 1)
            ))
        } else {
            0
        };
        if !header.reference {
            order = order.wrapping_add(sps.offset_for_non_ref_pic);
        }
        let top = order.wrapping_add(decode.delta_pic_order_cnt0);
        let bottom = top
            .wrapping_add(sps.offset_for_top_to_bottom_field)
            .wrapping_add(decode.delta_pic_order_cnt1);
        (top, bottom)
    }

    /// Builds the reference list of a P slice, 8.2.4.
    fn references(&self, header: &mut Header, decode: &DecodeParams) -> Result<()> {
        if header.params.slice_type != SLICE_P {
            return Ok(());
        }
        if self.kept.is_empty() {
            return Err(bad("the video does not start with a key frame"));
        }
        // Newest short-term pictures first, then long-term ones by index.
        let mut list: Vec<usize> = (0..self.kept.len()).collect();
        list.sort_by_key(|&i| {
            self.kept.get(i).map(|k| match k.long_term {
                None => (0, -k.number),
                Some(index) => (1, index),
            })
        });
        let size = usize::from(header.params.num_ref_idx_l0_active_minus1) + 1;
        let (sps, _) = self.sets.active(header.pps)?;
        let max = 1 << (u32::from(sps.log2_max_frame_num_minus4) + 4);
        let current = header.frame_num;
        let mut predicted = current;
        for (position, &(operation, value)) in header.reorder.iter().enumerate() {
            let wanted = if operation == 2 {
                self.kept.iter().position(|k| k.long_term == Some(value))
            } else {
                let step = if operation == 0 {
                    -value - 1
                } else {
                    value + 1
                };
                predicted = (predicted + step).rem_euclid(max);
                let number = if predicted > current {
                    predicted - max
                } else {
                    predicted
                };
                self.kept
                    .iter()
                    .position(|k| k.long_term.is_none() && k.number == number)
            };
            let wanted = wanted.ok_or_else(|| bad("missing reference picture"))?;
            // The picture moves to `position`, the others close the gap.
            let mut seen = 0;
            list.retain(|&i| {
                seen += 1;
                i != wanted || seen <= position
            });
            list.insert(position.min(list.len()), wanted);
        }
        list.truncate(size);
        for (slot, index) in header.params.ref_pic_list0.iter_mut().zip(list) {
            debug_assert!(decode.dpb.get(index).is_some_and(|d| d.flags != 0));
            *slot = Reference {
                fields: FRAME,
                index: number::low(number::size(index).into()),
            };
        }
        Ok(())
    }

    /// Updates the references after a picture, 8.2.5.
    fn finish(&mut self, header: &Header, picture: &Picture<'_>, time: u64) {
        let decode = &picture.decode;
        let current = header.frame_num;
        self.frame_num = current;
        if !header.reference {
            return;
        }
        let mut new = Kept {
            time,
            frame_num: current,
            number: current,
            long_term: header.long_term.then_some(0),
            order: (decode.top_field_order_cnt, decode.bottom_field_order_cnt),
        };
        for marking in header.marking.iter().flatten() {
            match *marking {
                Marking::Unused(back) => self
                    .kept
                    .retain(|k| k.long_term.is_some() || k.number != current - back),
                Marking::UnusedLongTerm(index) => {
                    self.kept.retain(|k| k.long_term != Some(index));
                }
                Marking::LongTerm(back, index) => {
                    self.kept.retain(|k| k.long_term != Some(index));
                    for kept in &mut self.kept {
                        if kept.long_term.is_none() && kept.number == current - back {
                            kept.long_term = Some(index);
                        }
                    }
                }
                Marking::Limit(limit) => {
                    self.kept.retain(|k| k.long_term.is_none_or(|i| i < limit));
                }
                Marking::Reset => {
                    // The picture counts as frame 0 of a new sequence.
                    self.kept.clear();
                    let start = new.order.0.min(new.order.1);
                    new.order.0 = new.order.0.wrapping_sub(start);
                    new.order.1 = new.order.1.wrapping_sub(start);
                    (new.frame_num, new.number) = (0, 0);
                    (self.frame_num, self.frame_offset) = (0, 0);
                    (self.order_msb, self.order_lsb) = (0, new.order.0);
                }
                Marking::Current(index) => {
                    self.kept.retain(|k| k.long_term != Some(index));
                    new.long_term = Some(index);
                }
            }
        }
        let limit = usize::from(picture.sps.max_num_ref_frames.max(1));
        while self.kept.len() >= limit {
            // Sliding window: the oldest short-term picture goes first.
            let oldest = self
                .kept
                .iter()
                .enumerate()
                .min_by_key(|(_, k)| (k.long_term.is_some(), k.number))
                .map(|(i, _)| i);
            self.kept.remove(oldest.unwrap_or(0));
        }
        self.kept.push(new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 800x480 baseline, two slices per picture, a key frame every 8 pictures.
    const VIDEO: &[u8] = include_bytes!("../tests/data/video.h264");

    /// Access units of [`VIDEO`]. Its parameter sets precede each key frame.
    fn pictures() -> Vec<Vec<u8>> {
        let mut list: Vec<Vec<u8>> = Vec::new();
        let mut complete = true;
        for nal in units(VIDEO) {
            let kind = nal[0] & 31;
            if complete && (kind == 7 || (kind == 1 && nal[1] & 0x80 != 0)) {
                list.push(Vec::new());
            }
            complete = matches!(kind, 1 | 5) && nal[1] & 0x80 == 0;
            let unit = list.last_mut().unwrap();
            unit.extend([0, 0, 1]);
            unit.extend(nal);
        }
        list
    }

    #[test]
    fn follows_references_across_key_frames() {
        let mut parser = Parser::default();
        let pictures = pictures();
        assert_eq!(pictures.len(), 12);
        for (i, unit) in pictures.iter().enumerate() {
            let picture = parser
                .parse(unit, u64::try_from(i).unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(picture.size, (800, 480));
            assert_eq!(picture.slices.len(), 2);
            let since_key = i % 8;
            assert_eq!(picture.decode.flags & DECODE_IDR != 0, since_key == 0);
            assert_eq!(usize::from(picture.decode.frame_num), since_key % 16);
            for slice in &picture.slices {
                let expected: Vec<u64> = (1..=since_key.min(2))
                    .map(|n| u64::try_from(i - n).unwrap())
                    .collect();
                let list: Vec<u64> = slice.params.ref_pic_list0
                    [..=usize::from(slice.params.num_ref_idx_l0_active_minus1)]
                    .iter()
                    .filter(|r| r.fields != 0)
                    .map(|r| picture.decode.dpb[usize::from(r.index)].reference_ts)
                    .collect();
                assert_eq!(list, expected, "picture {i}");
            }
        }
        // The oldest reference was replaced.
        assert_eq!(parser.kept().collect::<Vec<_>>(), [10, 11]);
    }

    fn kept(time: u64, number: i32, long_term: Option<i32>) -> Kept {
        Kept {
            time,
            frame_num: number,
            number,
            long_term,
            order: (0, 0),
        }
    }

    /// The reference list for `reorder`, as times.
    fn list(parser: &mut Parser, active: u8, reorder: &[(u32, i32)]) -> Result<Vec<u64>> {
        let pictures = pictures();
        let mut header = header(units(&pictures[1]).next().unwrap(), &parser.sets)?;
        header.frame_num = 6;
        header.params.num_ref_idx_l0_active_minus1 = active - 1;
        header.reorder = reorder.to_vec();
        let decode = parser.begin(&header)?;
        parser.references(&mut header, &decode)?;
        Ok(header
            .params
            .ref_pic_list0
            .iter()
            .filter(|r| r.fields != 0)
            .map(|r| decode.dpb[usize::from(r.index)].reference_ts)
            .collect())
    }

    #[test]
    fn orders_and_marks_references_like_the_specification() {
        let mut parser = Parser::default();
        parser.parse(&pictures()[0], 0).unwrap();
        // Frame numbers wrap at 16, so 15 is older than 5 here.
        parser.kept = vec![
            kept(1, 15, None),
            kept(2, 4, None),
            kept(3, 5, None),
            kept(4, 0, Some(1)),
            kept(5, 0, Some(0)),
        ];
        assert_eq!(list(&mut parser, 5, &[]).unwrap(), [3, 2, 1, 5, 4]);
        assert_eq!(list(&mut parser, 2, &[]).unwrap(), [3, 2]);
        // Two back moves to the front, then long-term picture 1 follows.
        let moved = list(&mut parser, 5, &[(0, 1), (2, 1)]).unwrap();
        assert_eq!(moved, [2, 4, 3, 1, 5]);
        // The same picture may be listed twice.
        let twice = list(&mut parser, 3, &[(0, 0), (1, 15)]).unwrap();
        assert_eq!(twice, [3, 3, 2]);
        assert!(list(&mut parser, 3, &[(0, 7)]).is_err());

        let pictures = pictures();
        let mark = |markings: &[Marking]| {
            let mut header = header(units(&pictures[1]).next().unwrap(), &parser.sets).unwrap();
            header.frame_num = 6;
            header.marking = Some(markings.to_vec());
            let mut parser = Parser {
                sets: Sets {
                    sps: parser.sets.sps.clone(),
                    pps: parser.sets.pps.clone(),
                },
                kept: parser.kept.clone(),
                ..Parser::default()
            };
            parser.sets.sps[0].0.max_num_ref_frames = 6;
            let decode = parser.begin(&header).unwrap();
            let picture = Picture {
                sps: parser.sets.sps[0].0,
                pps: parser.sets.pps[0],
                decode,
                slices: vec![],
                size: (0, 0),
            };
            parser.finish(&header, &picture, 9);
            parser
                .kept
                .iter()
                .map(|k| (k.time, k.long_term))
                .collect::<Vec<_>>()
        };
        let long = [(4, Some(1)), (5, Some(0))];
        let with = |short: &[u64], rest: &[(u64, Option<i32>)]| {
            let short = short.iter().map(|&t| (t, None));
            short.chain(rest.iter().copied()).collect::<Vec<_>>()
        };
        let new = (9, None);
        assert_eq!(
            mark(&[Marking::Unused(7)]),
            with(&[2, 3], &[long[0], long[1], new])
        );
        assert_eq!(
            mark(&[Marking::UnusedLongTerm(1)]),
            with(&[1, 2, 3], &[long[1], new])
        );
        assert_eq!(
            mark(&[Marking::LongTerm(1, 0)]),
            with(&[1, 2], &[(3, Some(0)), long[0], new])
        );
        assert_eq!(
            mark(&[Marking::Limit(1)]),
            with(&[1, 2, 3], &[long[1], new])
        );
        assert_eq!(mark(&[Marking::Reset]), [new]);
        assert_eq!(
            mark(&[Marking::Current(1)]),
            with(&[1, 2, 3], &[long[1], (9, Some(1))])
        );
        // Without any room, the oldest short-term picture goes.
        assert_eq!(mark(&[]).len(), 6);
    }

    #[test]
    fn damaged_streams_never_panic() {
        let pictures = pictures();
        let mut random = crate::test::Random(7);
        for _ in 0..3000 {
            let mut parser = Parser::default();
            for (i, unit) in pictures.iter().enumerate().take(4) {
                let mut unit = unit.clone();
                for _ in 0..random.below(4) {
                    // Headers are at the start of the units.
                    let at = random.below(unit.len().min(60));
                    unit[at] ^= 1 << random.below(8);
                }
                if let Ok(Some(picture)) = parser.parse(&unit, u64::try_from(i).unwrap()) {
                    assert!(parser.kept.len() <= 16);
                    assert!(!picture.slices.is_empty());
                }
            }
            let _ = parser.parse(&random.bytes(200), 9);
        }
        // Decoding cannot start in the middle.
        let mut parser = Parser::default();
        assert!(parser.parse(&pictures[1], 0).is_err());
        assert!(parser.parse(&[], 0).unwrap().is_none());
    }
}
