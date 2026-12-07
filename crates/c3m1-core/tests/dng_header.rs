//! Binary TIFF/EP + DNG 1.4 IFD parser tests verifying `build_dng_header()`.

use c3m1_core::dng::{
    build_dng_header, CfaPattern, DngBitDepth, DngConfig, Orientation, Rational, SignedRational,
    DEFAULT_AS_SHOT_NEUTRAL, DEFAULT_COLOR_MATRIX_1, DEFAULT_NOISE_PROFILE, DNG_HEADER_SIZE,
    ILLUMINANT_D65,
};

#[derive(Debug, PartialEq, Eq)]
struct IfdEntry {
    tag: u16,
    ty: u16,
    count: u32,
    raw_value: [u8; 4],
}

impl IfdEntry {
    fn inline_u16(&self) -> u16 {
        u16::from_le_bytes([self.raw_value[0], self.raw_value[1]])
    }

    fn inline_u32(&self) -> u32 {
        u32::from_le_bytes(self.raw_value)
    }

    fn offset(&self) -> usize {
        usize::try_from(self.inline_u32()).expect("IFD offset fits in usize")
    }
}

fn read_u16(buf: &[u8; DNG_HEADER_SIZE], offset: usize) -> u16 {
    u16::from_le_bytes([buf[offset], buf[offset + 1]])
}

fn read_u32(buf: &[u8; DNG_HEADER_SIZE], offset: usize) -> u32 {
    u32::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ])
}

fn read_i32(buf: &[u8; DNG_HEADER_SIZE], offset: usize) -> i32 {
    i32::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ])
}

fn read_f64(buf: &[u8; DNG_HEADER_SIZE], offset: usize) -> f64 {
    f64::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
        buf[offset + 4],
        buf[offset + 5],
        buf[offset + 6],
        buf[offset + 7],
    ])
}

fn parse_ifd_entry(buf: &[u8; DNG_HEADER_SIZE], ifd_offset: usize, index: usize) -> IfdEntry {
    let base = ifd_offset + 2 + index * 12;
    IfdEntry {
        tag: read_u16(buf, base),
        ty: read_u16(buf, base + 2),
        count: read_u32(buf, base + 4),
        raw_value: [buf[base + 8], buf[base + 9], buf[base + 10], buf[base + 11]],
    }
}

#[test]
fn tiff_header_and_ifd_tag_order_are_strictly_ascending_and_sector_aligned() {
    let header = build_dng_header(&DngConfig::vga_8bit());

    assert_eq!(header.len(), 512);
    assert_eq!(
        &header[0..2],
        b"II",
        "TIFF byte order must be little-endian"
    );
    assert_eq!(read_u16(&header, 2), 42, "TIFF magic must be 42");
    assert_eq!(read_u32(&header, 4), 8, "IFD0 must begin at byte offset 8");
    assert_eq!(read_u16(&header, 8), 28, "expected 28 DNG 1.4 IFD0 tags");
    assert_eq!(read_u32(&header, 8 + 2 + 28 * 12), 0, "next IFD must be 0");
    assert_eq!(&header[507..512], &[0, 0, 0, 0, 0]);

    let tags = [
        parse_ifd_entry(&header, 8, 0).tag,
        parse_ifd_entry(&header, 8, 1).tag,
        parse_ifd_entry(&header, 8, 2).tag,
        parse_ifd_entry(&header, 8, 3).tag,
        parse_ifd_entry(&header, 8, 4).tag,
        parse_ifd_entry(&header, 8, 5).tag,
        parse_ifd_entry(&header, 8, 6).tag,
        parse_ifd_entry(&header, 8, 7).tag,
        parse_ifd_entry(&header, 8, 8).tag,
        parse_ifd_entry(&header, 8, 9).tag,
        parse_ifd_entry(&header, 8, 10).tag,
        parse_ifd_entry(&header, 8, 11).tag,
        parse_ifd_entry(&header, 8, 12).tag,
        parse_ifd_entry(&header, 8, 13).tag,
        parse_ifd_entry(&header, 8, 14).tag,
        parse_ifd_entry(&header, 8, 15).tag,
        parse_ifd_entry(&header, 8, 16).tag,
        parse_ifd_entry(&header, 8, 17).tag,
        parse_ifd_entry(&header, 8, 18).tag,
        parse_ifd_entry(&header, 8, 19).tag,
        parse_ifd_entry(&header, 8, 20).tag,
        parse_ifd_entry(&header, 8, 21).tag,
        parse_ifd_entry(&header, 8, 22).tag,
        parse_ifd_entry(&header, 8, 23).tag,
        parse_ifd_entry(&header, 8, 24).tag,
        parse_ifd_entry(&header, 8, 25).tag,
        parse_ifd_entry(&header, 8, 26).tag,
        parse_ifd_entry(&header, 8, 27).tag,
    ];
    assert!(
        tags.is_sorted_by(|a, b| a < b),
        "tags not sorted: {tags:X?}"
    );
}

#[test]
fn decodes_baseline_tiff_tags_and_512_byte_strip_offset() {
    let cfg = DngConfig::vga_8bit();
    let header = build_dng_header(&cfg);

    let e0 = parse_ifd_entry(&header, 8, 0);
    let e1 = parse_ifd_entry(&header, 8, 1);
    let e2 = parse_ifd_entry(&header, 8, 2);
    let e3 = parse_ifd_entry(&header, 8, 3);
    let e4 = parse_ifd_entry(&header, 8, 4);
    let e5 = parse_ifd_entry(&header, 8, 5);
    let e6 = parse_ifd_entry(&header, 8, 6);
    let e7 = parse_ifd_entry(&header, 8, 7);
    let e8 = parse_ifd_entry(&header, 8, 8);
    let e9 = parse_ifd_entry(&header, 8, 9);
    let e10 = parse_ifd_entry(&header, 8, 10);
    let e11 = parse_ifd_entry(&header, 8, 11);
    let e12 = parse_ifd_entry(&header, 8, 12);
    let e13 = parse_ifd_entry(&header, 8, 13);
    let e14 = parse_ifd_entry(&header, 8, 14);
    let e15 = parse_ifd_entry(&header, 8, 15);
    let e16 = parse_ifd_entry(&header, 8, 16);

    assert_eq!(
        (e0.tag, e0.ty, e0.count, e0.inline_u32()),
        (0x00FE, 4, 1, 0)
    );
    assert_eq!(
        (e1.tag, e1.ty, e1.count, e1.inline_u32()),
        (0x0100, 4, 1, 640)
    );
    assert_eq!(
        (e2.tag, e2.ty, e2.count, e2.inline_u32()),
        (0x0101, 4, 1, 480)
    );
    assert_eq!(
        (e3.tag, e3.ty, e3.count, e3.inline_u16()),
        (0x0102, 3, 1, 8)
    );
    assert_eq!(
        (e4.tag, e4.ty, e4.count, e4.inline_u16()),
        (0x0103, 3, 1, 1)
    );
    assert_eq!(
        (e5.tag, e5.ty, e5.count, e5.inline_u16()),
        (0x0106, 3, 1, 32_803)
    );
    assert_eq!(
        (e6.tag, e6.ty, e6.count, e6.offset() % 2),
        (0x010F, 2, 7, 0)
    );
    assert_eq!(&header[e6.offset()..e6.offset() + 7], b"Cangye\0");
    assert_eq!(
        (e7.tag, e7.ty, e7.count, e7.offset() % 2),
        (0x0110, 2, 10, 0)
    );
    assert_eq!(&header[e7.offset()..e7.offset() + 10], b"C3 Mark I\0");
    assert_eq!(
        (e8.tag, e8.ty, e8.count, e8.inline_u32()),
        (0x0111, 4, 1, 512)
    );
    assert_eq!(
        (e9.tag, e9.ty, e9.count, e9.inline_u16()),
        (0x0112, 3, 1, 1)
    );
    assert_eq!(
        (e10.tag, e10.ty, e10.count, e10.inline_u16()),
        (0x0115, 3, 1, 1)
    );
    assert_eq!(
        (e11.tag, e11.ty, e11.count, e11.inline_u32()),
        (0x0116, 4, 1, 480)
    );
    assert_eq!(
        (e12.tag, e12.ty, e12.count, e12.inline_u32()),
        (0x0117, 4, 1, 307_200)
    );
    assert_eq!((e13.tag, e13.ty, e13.count), (0x011A, 5, 1));
    assert_eq!(
        (
            read_u32(&header, e13.offset()),
            read_u32(&header, e13.offset() + 4)
        ),
        (72, 1)
    );
    assert_eq!((e14.tag, e14.ty, e14.count), (0x011B, 5, 1));
    assert_eq!(
        (
            read_u32(&header, e14.offset()),
            read_u32(&header, e14.offset() + 4)
        ),
        (72, 1)
    );
    assert_eq!(
        (e15.tag, e15.ty, e15.count, e15.inline_u16()),
        (0x011C, 3, 1, 1)
    );
    assert_eq!(
        (e16.tag, e16.ty, e16.count, e16.inline_u16()),
        (0x0128, 3, 1, 2)
    );
    assert_eq!(cfg.total_file_size(), 512 + 307_200);
}

#[test]
fn decodes_dng_1_4_cfa_color_calibration_and_noise_profile() {
    let header = build_dng_header(&DngConfig::vga_8bit());

    let e17 = parse_ifd_entry(&header, 8, 17);
    let e18 = parse_ifd_entry(&header, 8, 18);
    let e19 = parse_ifd_entry(&header, 8, 19);
    let e20 = parse_ifd_entry(&header, 8, 20);
    let e21 = parse_ifd_entry(&header, 8, 21);
    let e22 = parse_ifd_entry(&header, 8, 22);
    let e23 = parse_ifd_entry(&header, 8, 23);
    let e24 = parse_ifd_entry(&header, 8, 24);
    let e25 = parse_ifd_entry(&header, 8, 25);
    let e26 = parse_ifd_entry(&header, 8, 26);
    let e27 = parse_ifd_entry(&header, 8, 27);

    assert_eq!(
        (e17.tag, e17.ty, e17.count, e17.raw_value),
        (0x828D, 3, 2, [2, 0, 2, 0])
    );
    assert_eq!(
        (e18.tag, e18.ty, e18.count, e18.raw_value),
        (0x828E, 1, 4, [2, 1, 1, 0])
    );
    assert_eq!(
        (e19.tag, e19.ty, e19.count, e19.raw_value),
        (0xC612, 1, 4, [1, 4, 0, 0])
    );
    assert_eq!(
        (e20.tag, e20.ty, e20.count, e20.raw_value),
        (0xC613, 1, 4, [1, 3, 0, 0])
    );
    assert_eq!(
        (e21.tag, e21.ty, e21.count, e21.offset() % 2),
        (0xC614, 2, 17, 0)
    );
    assert_eq!(
        &header[e21.offset()..e21.offset() + 17],
        b"Cangye C3 Mark I\0"
    );
    assert_eq!(
        (e22.tag, e22.ty, e22.count, e22.inline_u32()),
        (0xC61A, 4, 1, 0)
    );
    assert_eq!(
        (e23.tag, e23.ty, e23.count, e23.inline_u32()),
        (0xC61D, 4, 1, 255)
    );

    assert_eq!((e24.tag, e24.ty, e24.count), (0xC621, 10, 9));
    let cm = e24.offset();
    assert_eq!(
        [
            SignedRational::new(read_i32(&header, cm), read_i32(&header, cm + 4)),
            SignedRational::new(read_i32(&header, cm + 8), read_i32(&header, cm + 12)),
            SignedRational::new(read_i32(&header, cm + 16), read_i32(&header, cm + 20)),
            SignedRational::new(read_i32(&header, cm + 24), read_i32(&header, cm + 28)),
            SignedRational::new(read_i32(&header, cm + 32), read_i32(&header, cm + 36)),
            SignedRational::new(read_i32(&header, cm + 40), read_i32(&header, cm + 44)),
            SignedRational::new(read_i32(&header, cm + 48), read_i32(&header, cm + 52)),
            SignedRational::new(read_i32(&header, cm + 56), read_i32(&header, cm + 60)),
            SignedRational::new(read_i32(&header, cm + 64), read_i32(&header, cm + 68)),
        ],
        DEFAULT_COLOR_MATRIX_1
    );

    assert_eq!((e25.tag, e25.ty, e25.count), (0xC628, 5, 3));
    let wb = e25.offset();
    assert_eq!(
        [
            Rational::new(read_u32(&header, wb), read_u32(&header, wb + 4)),
            Rational::new(read_u32(&header, wb + 8), read_u32(&header, wb + 12)),
            Rational::new(read_u32(&header, wb + 16), read_u32(&header, wb + 20)),
        ],
        DEFAULT_AS_SHOT_NEUTRAL
    );

    assert_eq!(
        (e26.tag, e26.ty, e26.count, e26.inline_u16()),
        (0xC65A, 3, 1, ILLUMINANT_D65)
    );

    assert_eq!((e27.tag, e27.ty, e27.count), (0xC761, 12, 2));
    let np = e27.offset();
    assert_eq!(np % 8, 0, "NoiseProfile doubles must be 8-byte aligned");
    assert_eq!(
        read_f64(&header, np).to_bits(),
        DEFAULT_NOISE_PROFILE[0].to_bits()
    );
    assert_eq!(
        read_f64(&header, np + 8).to_bits(),
        DEFAULT_NOISE_PROFILE[1].to_bits()
    );
}

#[test]
fn builds_shifted_16bit_dng_header_with_custom_geometry_and_cfa() {
    let cfg = DngConfig {
        width: 320,
        height: 240,
        bit_depth: DngBitDepth::Bits16,
        orientation: Orientation::BottomRight,
        cfa_pattern: CfaPattern::Rggb,
        black_level: 512,
        ..DngConfig::vga_16bit()
    };

    let header = build_dng_header(&cfg);
    assert_eq!(parse_ifd_entry(&header, 8, 1).inline_u32(), 320);
    assert_eq!(parse_ifd_entry(&header, 8, 2).inline_u32(), 240);
    assert_eq!(parse_ifd_entry(&header, 8, 3).inline_u16(), 16);
    assert_eq!(parse_ifd_entry(&header, 8, 8).inline_u32(), 512);
    assert_eq!(parse_ifd_entry(&header, 8, 9).inline_u16(), 3);
    assert_eq!(parse_ifd_entry(&header, 8, 12).inline_u32(), 320 * 240 * 2);
    assert_eq!(parse_ifd_entry(&header, 8, 18).raw_value, [0, 1, 1, 2]);
    assert_eq!(parse_ifd_entry(&header, 8, 22).inline_u32(), 512);
    assert_eq!(parse_ifd_entry(&header, 8, 23).inline_u32(), 65_280);
    assert_eq!(cfg.total_file_size(), 512 + 320 * 240 * 2);
}
