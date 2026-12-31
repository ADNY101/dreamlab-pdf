//! QR Model 2, version 4-L (one block), byte mode, mask zero. The payload
//! is always a short ASCII URL. No external QR service or image asset.
pub(super) const N: usize = 33;
pub(super) type Grid = [[bool; N]; N];
fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut v = 0;
    while b != 0 {
        if b & 1 != 0 {
            v ^= a;
        }
        b >>= 1;
        a = (a << 1) ^ if a & 128 != 0 { 0x1d } else { 0 };
    }
    v
}
fn words(url: &str) -> Option<Vec<u8>> {
    if url.len() > 78 || !url.is_ascii() {
        return None;
    }
    let mut data = vec![0x40 | (url.len() >> 4) as u8];
    let mut low = (url.len() as u8) << 4;
    for b in url.bytes() {
        data.push(low | (b >> 4));
        low = b << 4;
    }
    data.push(low);
    data.extend([0xec, 0x11].into_iter().cycle().take(80 - data.len()));
    let mut poly = vec![1];
    let mut root = 1;
    for _ in 0..20 {
        let mut next = vec![0; poly.len() + 1];
        for (j, &c) in poly.iter().enumerate() {
            next[j] ^= c;
            next[j + 1] ^= mul(c, root);
        }
        poly = next;
        root = mul(root, 2);
    }
    let mut rem = [0u8; 20];
    for &b in &data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[19] = 0;
        for (d, &c) in rem.iter_mut().zip(&poly[1..]) {
            *d ^= mul(factor, c);
        }
    }
    data.extend(rem);
    Some(data)
}
pub(super) fn code(url: &str) -> Option<Grid> {
    let bytes = words(url)?;
    let mut out = [[false; N]; N];
    let mut used = out;
    let mut set = |x: usize, y: usize, on: bool| {
        out[y][x] = on;
        used[y][x] = true;
    };
    for i in 0..N {
        set(6, i, i % 2 == 0);
        set(i, 6, i % 2 == 0);
    }
    for (cx, cy) in [(3, 3), (N - 4, 3), (3, N - 4), (26, 26)] {
        let align = cx == 26;
        for y in 0..N {
            for x in 0..N {
                let d = x.abs_diff(cx).max(y.abs_diff(cy));
                if align && d <= 2 {
                    set(x, y, d != 1);
                }
                if !align && d <= 4 {
                    set(x, y, d != 2 && d != 4);
                }
            }
        }
    }
    let fmt = |i: usize| 0x77c4usize & (1 << i) != 0;
    for i in 0..6 {
        set(8, i, fmt(i));
    }
    set(8, 7, fmt(6));
    set(8, 8, fmt(7));
    set(7, 8, fmt(8));
    for i in 9..15 {
        set(14 - i, 8, fmt(i));
    }
    for i in 0..8 {
        set(N - 1 - i, 8, fmt(i));
    }
    for i in 8..15 {
        set(8, N - 15 + i, fmt(i));
    }
    set(8, N - 8, true);
    let mut n = 0;
    let mut up = true;
    let mut right = N - 1;
    while right > 0 {
        if right == 6 {
            right -= 1;
        }
        for row in 0..N {
            let y = if up { N - 1 - row } else { row };
            for x in [right, right - 1] {
                if used[y][x] {
                    continue;
                }
                let bit = bytes.get(n / 8).is_some_and(|b| b & (128u8 >> (n % 8)) != 0);
                out[y][x] = bit ^ ((x + y) % 2 == 0);
                n += 1;
            }
        }
        up = !up;
        right = right.saturating_sub(2);
    }
    (n == 807).then_some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_url_fits_one_block() {
        let url = "https://192.168.255.254:65535/#abcdefghijklmnopqrstuv";
        let qr = code(url).unwrap();
        // Weighted reference from an independent version 4-L byte encoder.
        assert_eq!(qr.iter().flatten().enumerate().filter(|(_, b)| **b).map(|(i, _)| (i + 1).pow(2)).sum::<usize>(), 239819424);
        assert!(qr[0][0] && !qr[1][1] && qr[3][3] && qr[26][26]);
        let data = words(url).unwrap();
        assert_eq!(data.len(), 100);
        let mut x = 1;
        for _ in 0..20 {
            assert_eq!(data.iter().fold(0, |v, b| mul(v, x) ^ b), 0);
            x = mul(x, 2);
        }
    }
}
