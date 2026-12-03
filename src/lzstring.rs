//! Pure-Rust LZ-String Base64 codec compatible with RPG Maker MV (.rpgsave).

use std::collections::{HashMap, HashSet};

const KEY_STR_BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";

fn base64_reverse(b: u8) -> u32 {
    match b {
        b'A'..=b'Z' => (b - b'A') as u32,
        b'a'..=b'z' => (b - b'a' + 26) as u32,
        b'0'..=b'9' => (b - b'0' + 52) as u32,
        b'+' => 62,
        b'/' => 63,
        b'=' => 64,
        _ => 0,
    }
}

pub fn compress_to_base64(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let units: Vec<u16> = input.encode_utf16().collect();
    let res = compress_core(&units, 6, |v| KEY_STR_BASE64[v as usize] as char);
    match res.len() % 4 {
        1 => format!("{res}==="),
        2 => format!("{res}=="),
        3 => format!("{res}="),
        _ => res,
    }
}

fn compress_core<F>(units: &[u16], bits_per_char: u32, get_char: F) -> String
where
    F: Fn(u32) -> char,
{
    let mut dict: HashMap<Vec<u16>, u32> = HashMap::new();
    let mut to_create: HashSet<Vec<u16>> = HashSet::new();
    let mut w: Vec<u16> = Vec::new();
    let mut enlarge_in: u32 = 2;
    let mut dict_size: u32 = 3;
    let mut num_bits: u32 = 2;
    let mut data_out = String::new();
    let mut data_val: u32 = 0;
    let mut data_pos: u32 = 0;

    let mut write_bits = |n_bits: u32, mut val: u32| {
        for _ in 0..n_bits {
            data_val = (data_val << 1) | (val & 1);
            if data_pos == bits_per_char - 1 {
                data_pos = 0;
                data_out.push(get_char(data_val));
                data_val = 0;
            } else {
                data_pos += 1;
            }
            val >>= 1;
        }
    };

    for &c in units {
        let c_key = vec![c];
        if !dict.contains_key(&c_key) {
            dict.insert(c_key.clone(), dict_size);
            dict_size += 1;
            to_create.insert(c_key);
        }
        let mut wc = w.clone();
        wc.push(c);
        if dict.contains_key(&wc) {
            w = wc;
        } else {
            if to_create.remove(&w) {
                let code = w[0] as u32;
                if code < 256 {
                    write_bits(num_bits, 0);
                    write_bits(8, code);
                } else {
                    write_bits(num_bits, 1);
                    write_bits(16, code);
                }
                enlarge_in -= 1;
                if enlarge_in == 0 {
                    enlarge_in = 1 << num_bits;
                    num_bits += 1;
                }
            } else if let Some(&code) = dict.get(&w) {
                write_bits(num_bits, code);
            }
            enlarge_in -= 1;
            if enlarge_in == 0 {
                enlarge_in = 1 << num_bits;
                num_bits += 1;
            }
            dict.insert(wc, dict_size);
            dict_size += 1;
            w = vec![c];
        }
    }

    if !w.is_empty() {
        if to_create.remove(&w) {
            let code = w[0] as u32;
            if code < 256 {
                write_bits(num_bits, 0);
                write_bits(8, code);
            } else {
                write_bits(num_bits, 1);
                write_bits(16, code);
            }
            enlarge_in -= 1;
            if enlarge_in == 0 {
                enlarge_in = 1 << num_bits;
                num_bits += 1;
            }
        } else if let Some(&code) = dict.get(&w) {
            write_bits(num_bits, code);
        }
        enlarge_in -= 1;
        if enlarge_in == 0 {
            num_bits += 1;
        }
    }

    write_bits(num_bits, 2);

    loop {
        data_val <<= 1;
        if data_pos == bits_per_char - 1 {
            data_out.push(get_char(data_val));
            break;
        } else {
            data_pos += 1;
        }
    }

    data_out
}

pub fn decompress_from_base64(input: &str) -> Option<String> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|&b| !b.is_ascii_whitespace())
        .collect();
    if cleaned.is_empty() {
        return Some(String::new());
    }
    decompress_core(&cleaned, 32, |idx| base64_reverse(cleaned[idx]))
}

fn decompress_core<F>(data: &[u8], reset_val: u32, get_next: F) -> Option<String>
where
    F: Fn(usize) -> u32,
{
    let length = data.len();
    let mut dict: Vec<Vec<u16>> = vec![vec![0], vec![1], vec![2]];
    let mut enlarge_in: u32 = 4;
    let mut dict_size: usize = 4;
    let mut num_bits: u32 = 3;
    let mut result: Vec<u16> = Vec::new();

    struct BitReader<'a, F> {
        length: usize,
        reset_val: u32,
        get_next: &'a F,
        data_val: u32,
        data_pos: u32,
        data_idx: usize,
    }

    impl<'a, F: Fn(usize) -> u32> BitReader<'a, F> {
        fn read_bits(&mut self, n_bits: u32) -> u32 {
            let mut bits: u32 = 0;
            let maxpower: u32 = 1 << n_bits;
            let mut power: u32 = 1;
            while power != maxpower {
                let resb = self.data_val & self.data_pos;
                self.data_pos >>= 1;
                if self.data_pos == 0 {
                    self.data_pos = self.reset_val;
                    self.data_val = if self.data_idx < self.length {
                        (self.get_next)(self.data_idx)
                    } else {
                        0
                    };
                    self.data_idx += 1;
                }
                if resb > 0 {
                    bits |= power;
                }
                power <<= 1;
            }
            bits
        }
    }

    let mut br = BitReader {
        length,
        reset_val,
        get_next: &get_next,
        data_val: get_next(0),
        data_pos: reset_val,
        data_idx: 1,
    };

    let first = br.read_bits(2);
    let c: u16 = match first {
        0 => br.read_bits(8) as u16,
        1 => br.read_bits(16) as u16,
        2 => return Some(String::new()),
        _ => return None,
    };

    dict.push(vec![c]);
    let mut w = vec![c];
    result.push(c);

    loop {
        if br.data_idx > length {
            return None;
        }
        let mut c_idx = br.read_bits(num_bits) as usize;
        if c_idx == 0 {
            let ch = br.read_bits(8) as u16;
            dict.push(vec![ch]);
            c_idx = dict_size;
            dict_size += 1;
            enlarge_in -= 1;
        } else if c_idx == 1 {
            let ch = br.read_bits(16) as u16;
            dict.push(vec![ch]);
            c_idx = dict_size;
            dict_size += 1;
            enlarge_in -= 1;
        } else if c_idx == 2 {
            return String::from_utf16(&result).ok();
        }

        if enlarge_in == 0 {
            enlarge_in = 1 << num_bits;
            num_bits += 1;
        }

        let entry = if c_idx < dict.len() {
            dict[c_idx].clone()
        } else if c_idx == dict_size {
            let mut e = w.clone();
            e.push(w[0]);
            e
        } else {
            return None;
        };

        result.extend_from_slice(&entry);

        let mut next_entry = w;
        next_entry.push(entry[0]);
        dict.push(next_entry);
        dict_size += 1;
        enlarge_in -= 1;
        w = entry;

        if enlarge_in == 0 {
            enlarge_in = 1 << num_bits;
            num_bits += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_utf8_and_cjk() {
        let sample =
            r#"{"party":{"_gold":999999,"_name":"梅露缇丝的冒险"},"switches":[null,true]}"#;
        let b64 = compress_to_base64(sample);
        let decoded = decompress_from_base64(&b64).expect("should decompress");
        assert_eq!(decoded, sample);
    }
}
