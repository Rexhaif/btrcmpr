use std::arch::aarch64::*;
const fn tables() -> ([[u8; 16]; 9], [[i16; 8]; 9]) {
    let mut pick = [[0; 16]; 9];
    let mut shift = [[0; 8]; 9];
    let mut w = 0;
    while w <= 8 {
        let mut j = 0;
        while j < 8 {
            let b = j * w;
            pick[w][2 * j] = (b / 8) as u8;
            pick[w][2 * j + 1] = (b / 8 + 1) as u8;
            shift[w][j] = -((b % 8) as i16);
            j += 1;
        }
        w += 1;
    }
    (pick, shift)
}
static TABLES: ([[u8; 16]; 9], [[i16; 8]; 9]) = tables();
#[inline(always)]
pub(crate) unsafe fn bits(p: *const u8, w: usize) -> uint16x8_t {
    unsafe {
        let data = vqtbl1q_u8(vld1q_u8(p), vld1q_u8(TABLES.0[w].as_ptr()));
        vandq_u16(
            vshlq_u16(vreinterpretq_u16_u8(data), vld1q_s16(TABLES.1[w].as_ptr())),
            vdupq_n_u16((1 << w) - 1),
        )
    }
}
