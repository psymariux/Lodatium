/* This file is generated. Do not edit manually. */
#[doc = r" The maximum supported view distance"]
pub const MAX_VIEW_DISTANCE: u8 = 32u8;
static VIEW_OFFSETS: [(i8, i8); 44251usize] = offsets(0);
#[doc = r" `N` offsets of `chunk_view_lut.bin`, two signed bytes each, starting at offset `first`."]
const fn offsets<const N: usize>(first: usize) -> [(i8, i8); N] {
    let bytes: &[u8; 107320usize] = include_bytes!("chunk_view_lut.bin");
    let mut offsets = [(0, 0); N];
    let mut index = 0;
    while index < N {
        let at = (first + index) * 2;
        offsets[index] = (bytes[at] as i8, bytes[at + 1] as i8);
        index += 1;
    }
    offsets
}
#[doc = r" Static precomputed lookup table for relative chunk offsets by view distance (0..=32)."]
pub static CHUNK_VIEW_LUT: [&[(i8, i8)]; 33usize] = [
    VIEW_OFFSETS.split_at(0usize).1.split_at(0usize).0,
    VIEW_OFFSETS.split_at(0usize).1.split_at(0usize).0,
    VIEW_OFFSETS.split_at(0usize).1.split_at(49usize).0,
    VIEW_OFFSETS.split_at(49usize).1.split_at(81usize).0,
    VIEW_OFFSETS.split_at(130usize).1.split_at(117usize).0,
    VIEW_OFFSETS.split_at(247usize).1.split_at(157usize).0,
    VIEW_OFFSETS.split_at(404usize).1.split_at(213usize).0,
    VIEW_OFFSETS.split_at(617usize).1.split_at(265usize).0,
    VIEW_OFFSETS.split_at(882usize).1.split_at(329usize).0,
    VIEW_OFFSETS.split_at(1211usize).1.split_at(401usize).0,
    VIEW_OFFSETS.split_at(1612usize).1.split_at(473usize).0,
    VIEW_OFFSETS.split_at(2085usize).1.split_at(557usize).0,
    VIEW_OFFSETS.split_at(2642usize).1.split_at(637usize).0,
    VIEW_OFFSETS.split_at(3279usize).1.split_at(733usize).0,
    VIEW_OFFSETS.split_at(4012usize).1.split_at(841usize).0,
    VIEW_OFFSETS.split_at(4853usize).1.split_at(945usize).0,
    VIEW_OFFSETS.split_at(5798usize).1.split_at(1057usize).0,
    VIEW_OFFSETS.split_at(6855usize).1.split_at(1169usize).0,
    VIEW_OFFSETS.split_at(8024usize).1.split_at(1301usize).0,
    VIEW_OFFSETS.split_at(9325usize).1.split_at(1437usize).0,
    VIEW_OFFSETS.split_at(10762usize).1.split_at(1573usize).0,
    VIEW_OFFSETS.split_at(12335usize).1.split_at(1713usize).0,
    VIEW_OFFSETS.split_at(14048usize).1.split_at(1873usize).0,
    VIEW_OFFSETS.split_at(15921usize).1.split_at(2025usize).0,
    VIEW_OFFSETS.split_at(17946usize).1.split_at(2181usize).0,
    VIEW_OFFSETS.split_at(20127usize).1.split_at(2349usize).0,
    VIEW_OFFSETS.split_at(22476usize).1.split_at(2533usize).0,
    VIEW_OFFSETS.split_at(25009usize).1.split_at(2725usize).0,
    VIEW_OFFSETS.split_at(27734usize).1.split_at(2905usize).0,
    VIEW_OFFSETS.split_at(30639usize).1.split_at(3089usize).0,
    VIEW_OFFSETS.split_at(33728usize).1.split_at(3297usize).0,
    VIEW_OFFSETS.split_at(37025usize).1.split_at(3501usize).0,
    VIEW_OFFSETS.split_at(40526usize).1.split_at(3725usize).0,
];
#[doc = r" The maximum supported Chebyshev / square radius (used for ticket levels and simulation distance)"]
pub const MAX_CHEBYSHEV_RADIUS: u8 = 48u8;
#[doc = r" Flat backing storage for all concentric Chebyshev offsets up to `MAX_CHEBYSHEV_RADIUS`."]
pub static CHEBYSHEV_OFFSETS: [(i8, i8); 9409usize] = offsets(44251usize);
#[doc = r" (start, end) index bounds in `CHEBYSHEV_OFFSETS` for each Chebyshev radius (0..=48)."]
pub static CHEBYSHEV_RING_BOUNDS: [(usize, usize); 49usize] = [
    (0usize, 1usize),
    (1usize, 9usize),
    (9usize, 25usize),
    (25usize, 49usize),
    (49usize, 81usize),
    (81usize, 121usize),
    (121usize, 169usize),
    (169usize, 225usize),
    (225usize, 289usize),
    (289usize, 361usize),
    (361usize, 441usize),
    (441usize, 529usize),
    (529usize, 625usize),
    (625usize, 729usize),
    (729usize, 841usize),
    (841usize, 961usize),
    (961usize, 1089usize),
    (1089usize, 1225usize),
    (1225usize, 1369usize),
    (1369usize, 1521usize),
    (1521usize, 1681usize),
    (1681usize, 1849usize),
    (1849usize, 2025usize),
    (2025usize, 2209usize),
    (2209usize, 2401usize),
    (2401usize, 2601usize),
    (2601usize, 2809usize),
    (2809usize, 3025usize),
    (3025usize, 3249usize),
    (3249usize, 3481usize),
    (3481usize, 3721usize),
    (3721usize, 3969usize),
    (3969usize, 4225usize),
    (4225usize, 4489usize),
    (4489usize, 4761usize),
    (4761usize, 5041usize),
    (5041usize, 5329usize),
    (5329usize, 5625usize),
    (5625usize, 5929usize),
    (5929usize, 6241usize),
    (6241usize, 6561usize),
    (6561usize, 6889usize),
    (6889usize, 7225usize),
    (7225usize, 7569usize),
    (7569usize, 7921usize),
    (7921usize, 8281usize),
    (8281usize, 8649usize),
    (8649usize, 9025usize),
    (9025usize, 9409usize),
];
#[doc = r" End index in `CHEBYSHEV_OFFSETS` for all chunks within Chebyshev radius (0..=48)."]
pub static CHEBYSHEV_SQUARE_BOUNDS: [usize; 49usize] = [
    1usize, 9usize, 25usize, 49usize, 81usize, 121usize, 169usize, 225usize, 289usize, 361usize,
    441usize, 529usize, 625usize, 729usize, 841usize, 961usize, 1089usize, 1225usize, 1369usize,
    1521usize, 1681usize, 1849usize, 2025usize, 2209usize, 2401usize, 2601usize, 2809usize,
    3025usize, 3249usize, 3481usize, 3721usize, 3969usize, 4225usize, 4489usize, 4761usize,
    5041usize, 5329usize, 5625usize, 5929usize, 6241usize, 6561usize, 6889usize, 7225usize,
    7569usize, 7921usize, 8281usize, 8649usize, 9025usize, 9409usize,
];
#[doc = r" Returns a precomputed slice of chunk offsets at exact Chebyshev radius `radius` (0..=48)."]
#[inline]
#[must_use]
pub fn get_chebyshev_ring(radius: u8) -> &'static [(i8, i8)] {
    let r = (radius as usize).min(MAX_CHEBYSHEV_RADIUS as usize);
    let (start, end) = CHEBYSHEV_RING_BOUNDS[r];
    &CHEBYSHEV_OFFSETS[start..end]
}
#[doc = r" Returns a precomputed slice of all chunk offsets within Chebyshev radius `radius` (0..=48), concentric-sorted."]
#[inline]
#[must_use]
pub fn get_chebyshev_square(radius: u8) -> &'static [(i8, i8)] {
    let r = (radius as usize).min(MAX_CHEBYSHEV_RADIUS as usize);
    let end = CHEBYSHEV_SQUARE_BOUNDS[r];
    &CHEBYSHEV_OFFSETS[..end]
}
