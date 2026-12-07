//! Binary TIFF/EP + DNG 1.4 IFD parser tests verifying `build_dng_header()`.

use c3m1_core::dng::{
    build_dng_header, CfaPattern, DngBitDepth, DngConfig, Orientation, Rational, SignedRational,
    DEFAULT_AS_SHOT_NEUTRAL, DEFAULT_COLOR_MATRIX_1, DEFAULT_NOISE_PROFILE, DNG_HEADER_SIZE,
    ILLUMINANT_D65,
};

#[derive(Clone, Copy)]
struct IfdEntry {
    tag: u16,
    ty: u16,
    count: u32,
    raw: [u8; 4],
}

impl IfdEntry {
    fn u16(self) -> u16 {
        u16::from_le_bytes([self.raw[0], self.raw[1]])
    }
    fn u32(self) -> u32 {
        u32::from_le_bytes(self.raw)
    }
    fn off(self) -> usize {
        usize::try_from(self.u32()).expect("IFD offset fits in usize")
    }
}

fn le_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le_i32(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le_f64(b: &[u8], o: usize) -> f64 {
    f64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn parse_ifd0(buf: &[u8; DNG_HEADER_SIZE]) -> [IfdEntry; 28] {
    core::array::from_fn(|i| {
        let base = 10 + i * 12;
        IfdEntry {
            tag: le_u16(buf, base),
            ty: le_u16(buf, base + 2),
            count: le_u32(buf, base + 4),
            raw: [buf[base + 8], buf[base + 9], buf[base + 10], buf[base + 11]],
        }
    })
}

#[test]
fn tiff_header_and_all_28_ifd0_tags_decode_accurately() {
    let cfg = DngConfig::vga_8bit();
    let hdr = build_dng_header(&cfg);

    assert_eq!(
        (&hdr[0..2], le_u16(&hdr, 2), le_u32(&hdr, 4)),
        (b"II".as_slice(), 42, 8)
    );
    assert_eq!((le_u16(&hdr, 8), le_u32(&hdr, 10 + 28 * 12)), (28, 0));
    assert_eq!(
        (&hdr[507..512], cfg.total_file_size()),
        ([0; 5].as_slice(), 512 + 307_200)
    );

    let e = parse_ifd0(&hdr);
    assert!(e.map(|x| x.tag).is_sorted_by(|a, b| a < b));

    let meta = e.map(|x| (x.tag, x.ty, x.count));
    #[rustfmt::skip]
    let expected_meta = [
        (0x00FE, 4, 1), (0x0100, 4, 1), (0x0101, 4, 1), (0x0102, 3, 1),
        (0x0103, 3, 1), (0x0106, 3, 1), (0x010F, 2, 7), (0x0110, 2, 10),
        (0x0111, 4, 1), (0x0112, 3, 1), (0x0115, 3, 1), (0x0116, 4, 1),
        (0x0117, 4, 1), (0x011A, 5, 1), (0x011B, 5, 1), (0x011C, 3, 1),
        (0x0128, 3, 1), (0x828D, 3, 2), (0x828E, 1, 4), (0xC612, 1, 4),
        (0xC613, 1, 4), (0xC614, 2, 17), (0xC61A, 4, 1), (0xC61D, 4, 1),
        (0xC621, 10, 9), (0xC628, 5, 3), (0xC65A, 3, 1), (0xC761, 12, 2),
    ];
    assert_eq!(meta, expected_meta);

    // Inline scalar and byte-packed tags.
    assert_eq!(
        [0, 1, 2, 8, 11, 12, 22, 23].map(|i| e[i].u32()),
        [0, 640, 480, 512, 480, 307_200, 0, 255]
    );
    assert_eq!(
        [3, 4, 5, 9, 10, 15, 16, 26].map(|i| e[i].u16()),
        [8, 1, 32_803, 1, 1, 1, 2, ILLUMINANT_D65]
    );
    assert_eq!(
        [17, 18, 19, 20].map(|i| e[i].raw),
        [[2, 0, 2, 0], [2, 1, 1, 0], [1, 4, 0, 0], [1, 3, 0, 0]]
    );

    // Out-of-line ASCII strings (word-aligned) and shared 72/1 resolution rational.
    assert_eq!([6, 7, 21].map(|i| e[i].off() % 2), [0, 0, 0]);
    assert_eq!(&hdr[e[6].off()..e[6].off() + 7], b"Cangye\0");
    assert_eq!(&hdr[e[7].off()..e[7].off() + 10], b"C3 Mark I\0");
    assert_eq!(&hdr[e[21].off()..e[21].off() + 17], b"Cangye C3 Mark I\0");
    let res = [13, 14].map(|i| (le_u32(&hdr, e[i].off()), le_u32(&hdr, e[i].off() + 4)));
    assert_eq!(res, [(72, 1), (72, 1)]);

    // Out-of-line ColorMatrix1, AsShotNeutral, and 8-byte-aligned NoiseProfile doubles.
    let cm = e[24].off();
    let parsed_cm: [SignedRational; 9] = core::array::from_fn(|i| {
        SignedRational::new(le_i32(&hdr, cm + i * 8), le_i32(&hdr, cm + i * 8 + 4))
    });
    assert_eq!(parsed_cm, DEFAULT_COLOR_MATRIX_1);

    let wb = e[25].off();
    let parsed_wb: [Rational; 3] = core::array::from_fn(|i| {
        Rational::new(le_u32(&hdr, wb + i * 8), le_u32(&hdr, wb + i * 8 + 4))
    });
    assert_eq!(parsed_wb, DEFAULT_AS_SHOT_NEUTRAL);

    let np = e[27].off();
    assert_eq!(np % 8, 0, "NoiseProfile doubles must be 8-byte aligned");
    let got_np = [le_f64(&hdr, np).to_bits(), le_f64(&hdr, np + 8).to_bits()];
    assert_eq!(got_np, DEFAULT_NOISE_PROFILE.map(f64::to_bits));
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

    let e = parse_ifd0(&build_dng_header(&cfg));
    assert_eq!(
        [1, 2, 8, 12, 22, 23].map(|i| e[i].u32()),
        [320, 240, 512, 320 * 240 * 2, 512, 65_280]
    );
    assert_eq!([3, 9].map(|i| e[i].u16()), [16, 3]);
    assert_eq!(
        (e[18].raw, cfg.total_file_size()),
        ([0, 1, 1, 2], 512 + 320 * 240 * 2)
    );
}
