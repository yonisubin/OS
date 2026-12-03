//! AES-128 and AES-256 encryption (FIPS 197), as used by GCM (only the
//! forward direction is needed). Table-based: not constant-time.

const SBOX: [u8; 256] = {
    // Computed at compile time from the multiplicative inverse in GF(2^8)
    // and the affine transform.
    let mut s = [0u8; 256];
    let mut p: u8 = 1;
    let mut q: u8 = 1;
    loop {
        // p *= 3
        p = p ^ (p << 1) ^ if p & 0x80 != 0 { 0x1b } else { 0 };
        // q /= 3
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        s[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    s[0] = 0x63;
    s
};

fn xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

/// An expanded AES key (10 or 14 rounds).
#[derive(Clone)]
pub struct Aes {
    rk: [[u8; 16]; 15],
    rounds: usize,
}

impl Aes {
    /// `key` must be 16 or 32 bytes.
    pub fn new(key: &[u8]) -> Aes {
        let nk = key.len() / 4;
        assert!(nk == 4 || nk == 8, "AES key must be 16 or 32 bytes");
        let rounds = nk + 6;
        let total = 4 * (rounds + 1);
        let mut w = [[0u8; 4]; 60];
        for i in 0..nk {
            w[i].copy_from_slice(&key[4 * i..4 * i + 4]);
        }
        let mut rcon = 1u8;
        for i in nk..total {
            let mut t = w[i - 1];
            if i % nk == 0 {
                t = [
                    SBOX[t[1] as usize] ^ rcon,
                    SBOX[t[2] as usize],
                    SBOX[t[3] as usize],
                    SBOX[t[0] as usize],
                ];
                rcon = xtime(rcon);
            } else if nk > 6 && i % nk == 4 {
                t = t.map(|b| SBOX[b as usize]);
            }
            for j in 0..4 {
                w[i][j] = w[i - nk][j] ^ t[j];
            }
        }
        let mut rk = [[0u8; 16]; 15];
        for r in 0..=rounds {
            for c in 0..4 {
                rk[r][4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c]);
            }
        }
        Aes { rk, rounds }
    }

    pub fn encrypt_block(&self, block: &mut [u8; 16]) {
        let mut s = *block;
        for i in 0..16 {
            s[i] ^= self.rk[0][i];
        }
        for r in 1..=self.rounds {
            // SubBytes + ShiftRows (state is column-major).
            let mut t = [0u8; 16];
            for c in 0..4 {
                for row in 0..4 {
                    t[4 * c + row] = SBOX[s[4 * ((c + row) % 4) + row] as usize];
                }
            }
            // MixColumns (not in the last round).
            if r != self.rounds {
                for c in 0..4 {
                    let a = [t[4 * c], t[4 * c + 1], t[4 * c + 2], t[4 * c + 3]];
                    let all = a[0] ^ a[1] ^ a[2] ^ a[3];
                    for row in 0..4 {
                        t[4 * c + row] = a[row] ^ all ^ xtime(a[row] ^ a[(row + 1) % 4]);
                    }
                }
            }
            for i in 0..16 {
                s[i] = t[i] ^ self.rk[r][i];
            }
        }
        *block = s;
    }
}
