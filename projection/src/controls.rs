//! H.264 control structures of the V4L2 stateless decoder interface, from
//! linux/v4l2-controls.h.

/// A control the driver copies as it is.
pub trait Control {
    const ID: u32;
}

const BASE: u32 = 0x00a4_0900;

macro_rules! control {
    ($name:ident, $offset:literal) => {
        impl Control for $name {
            const ID: u32 = BASE + $offset;
        }
    };
}

pub const SPS_DELTA_ALWAYS_ZERO: u32 = 0x04;
pub const SPS_GAPS_ALLOWED: u32 = 0x08;
pub const SPS_FRAMES_ONLY: u32 = 0x10;
pub const SPS_DIRECT_8X8: u32 = 0x40;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Sps {
    pub profile_idc: u8,
    pub constraint_set_flags: u8,
    pub level_idc: u8,
    pub id: u8,
    pub chroma_format_idc: u8,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub log2_max_frame_num_minus4: u8,
    pub pic_order_cnt_type: u8,
    pub log2_max_pic_order_cnt_lsb_minus4: u8,
    pub max_num_ref_frames: u8,
    pub num_ref_frames_in_pic_order_cnt_cycle: u8,
    pub offset_for_ref_frame: [i32; 255],
    pub offset_for_non_ref_pic: i32,
    pub offset_for_top_to_bottom_field: i32,
    pub pic_width_in_mbs_minus1: u16,
    pub pic_height_in_map_units_minus1: u16,
    pub flags: u32,
}
control!(Sps, 2);

pub const PPS_CABAC: u16 = 0x01;
pub const PPS_PIC_ORDER_PRESENT: u16 = 0x02;
pub const PPS_DEBLOCKING_CONTROL: u16 = 0x08;
pub const PPS_CONSTRAINED_INTRA: u16 = 0x10;
pub const PPS_REDUNDANT_PICTURES: u16 = 0x20;
pub const PPS_TRANSFORM_8X8: u16 = 0x40;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Pps {
    pub id: u8,
    pub sps_id: u8,
    pub num_slice_groups_minus1: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub weighted_bipred_idc: u8,
    pub pic_init_qp_minus26: i8,
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    pub flags: u16,
}
control!(Pps, 3);

/// Raster order. All 16 when a stream has no scaling lists.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ScalingMatrix {
    pub lists_4x4: [[u8; 16]; 6],
    pub lists_8x8: [[u8; 64]; 6],
}
control!(ScalingMatrix, 4);

pub const FLAT: ScalingMatrix = ScalingMatrix {
    lists_4x4: [[16; 16]; 6],
    lists_8x8: [[16; 64]; 6],
};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reference {
    pub fields: u8,
    /// Position in [`DecodeParams::dpb`].
    pub index: u8,
}

pub const NO_REFERENCE: Reference = Reference {
    fields: 0,
    index: 0xff,
};
pub const FRAME: u8 = 3;

pub const SLICE_P: u8 = 0;
pub const SLICE_I: u8 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SliceParams {
    pub header_bit_size: u32,
    pub first_mb_in_slice: u32,
    pub slice_type: u8,
    pub colour_plane_id: u8,
    pub redundant_pic_cnt: u8,
    pub cabac_init_idc: u8,
    pub slice_qp_delta: i8,
    pub slice_qs_delta: i8,
    pub disable_deblocking_filter_idc: u8,
    pub slice_alpha_c0_offset_div2: i8,
    pub slice_beta_offset_div2: i8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub reserved: u8,
    pub ref_pic_list0: [Reference; 32],
    pub ref_pic_list1: [Reference; 32],
    pub flags: u32,
}
control!(SliceParams, 6);

pub const DPB_VALID: u32 = 1;
pub const DPB_ACTIVE: u32 = 2;
pub const DPB_LONG_TERM: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DpbEntry {
    /// Timestamp of the output buffer the picture was decoded from.
    pub reference_ts: u64,
    pub pic_num: u32,
    pub frame_num: u16,
    pub fields: u8,
    pub reserved: [u8; 5],
    pub top_field_order_cnt: i32,
    pub bottom_field_order_cnt: i32,
    pub flags: u32,
}

pub const DECODE_IDR: u32 = 1;
pub const DECODE_P: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DecodeParams {
    pub dpb: [DpbEntry; 16],
    pub nal_ref_idc: u16,
    pub frame_num: u16,
    pub top_field_order_cnt: i32,
    pub bottom_field_order_cnt: i32,
    pub idr_pic_id: u16,
    pub pic_order_cnt_lsb: u16,
    pub delta_pic_order_cnt_bottom: i32,
    pub delta_pic_order_cnt0: i32,
    pub delta_pic_order_cnt1: i32,
    pub dec_ref_pic_marking_bit_size: u32,
    pub pic_order_cnt_bit_size: u32,
    pub slice_group_change_cycle: u32,
    pub reserved: u32,
    pub flags: u32,
}
control!(DecodeParams, 7);
