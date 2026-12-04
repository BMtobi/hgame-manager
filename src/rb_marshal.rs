//! Arena-based lossless Ruby Marshal 4.8 reader and writer for RGSS (.rxdata, .rvdata, .rvdata2).

use std::collections::HashMap;

use crate::error::{CheatError, CheatResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub usize);

#[derive(Debug, Clone)]
pub enum RubyVal {
    Nil,
    Bool(bool),
    Fixnum(i64),
    Bignum(i128),
    Float(Vec<u8>),
    Symbol(Vec<u8>),
    String {
        raw: Vec<u8>,
        ivars: Vec<(Vec<u8>, NodeId)>,
    },
    Array(Vec<NodeId>),
    Hash {
        pairs: Vec<(NodeId, NodeId)>,
        default_val: Option<NodeId>,
    },
    Object {
        class_sym: Vec<u8>,
        ivars: Vec<(Vec<u8>, NodeId)>,
    },
    Userdef {
        class_sym: Vec<u8>,
        data: Vec<u8>,
        ivars: Vec<(Vec<u8>, NodeId)>,
    },
    UserMarshal {
        class_sym: Vec<u8>,
        wrapped: NodeId,
    },
    Struct {
        class_sym: Vec<u8>,
        members: Vec<(Vec<u8>, NodeId)>,
    },
    Class(Vec<u8>),
    Module(Vec<u8>),
    Regexp {
        pattern: Vec<u8>,
        options: u8,
        ivars: Vec<(Vec<u8>, NodeId)>,
    },
    Userclass {
        class_sym: Vec<u8>,
        wrapped: NodeId,
    },
    Extended {
        mod_sym: Vec<u8>,
        wrapped: NodeId,
    },
}

pub fn decode_ruby_bytes(raw: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    let (cow, _, had_err) = encoding_rs::SHIFT_JIS.decode(raw);
    if !had_err {
        return cow.into_owned();
    }
    let (cow_gbk, _, _) = encoding_rs::GBK.decode(raw);
    cow_gbk.into_owned()
}

/// Arena storing one or more sequential Ruby Marshal 4.8 root objects.
#[derive(Debug, Clone)]
pub struct MarshalDoc {
    pub roots: Vec<NodeId>,
    pub nodes: Vec<RubyVal>,
}

impl MarshalDoc {
    pub fn alloc(&mut self, val: RubyVal) -> NodeId {
        let id = NodeId(self.nodes.len());
        self.nodes.push(val);
        id
    }

    pub fn get(&self, id: NodeId) -> &RubyVal {
        &self.nodes[id.0]
    }

    pub fn get_mut(&mut self, id: NodeId) -> &mut RubyVal {
        &mut self.nodes[id.0]
    }

    pub fn obj_class(&self, id: NodeId) -> Option<String> {
        match self.get(id) {
            RubyVal::Object { class_sym, .. } => Some(decode_ruby_bytes(class_sym)),
            _ => None,
        }
    }

    pub fn obj_ivar(&self, id: NodeId, name: &str) -> Option<NodeId> {
        let target = if name.starts_with('@') {
            name.as_bytes().to_vec()
        } else {
            format!("@{name}").into_bytes()
        };
        if let RubyVal::Object { ivars, .. } = self.get(id) {
            for (k, v) in ivars {
                if k == &target {
                    return Some(*v);
                }
            }
        }
        None
    }

    pub fn obj_set_ivar(&mut self, id: NodeId, name: &str, val_id: NodeId) {
        let target = if name.starts_with('@') {
            name.as_bytes().to_vec()
        } else {
            format!("@{name}").into_bytes()
        };
        if let RubyVal::Object { ivars, .. } = self.get_mut(id) {
            for (k, v) in ivars.iter_mut() {
                if k == &target {
                    *v = val_id;
                    return;
                }
            }
            ivars.push((target, val_id));
        }
    }

    pub fn as_i64(&self, id: NodeId) -> Option<i64> {
        match self.get(id) {
            RubyVal::Fixnum(v) => Some(*v),
            RubyVal::Bignum(v) => i64::try_from(*v).ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self, id: NodeId) -> bool {
        !matches!(self.get(id), RubyVal::Nil | RubyVal::Bool(false))
    }

    pub fn as_string(&self, id: NodeId) -> String {
        match self.get(id) {
            RubyVal::String { raw, .. } | RubyVal::Symbol(raw) => decode_ruby_bytes(raw),
            RubyVal::Nil => String::new(),
            RubyVal::Fixnum(v) => v.to_string(),
            RubyVal::Bool(b) => b.to_string(),
            _ => String::new(),
        }
    }

    pub fn table_unpack_1d(&self, id: NodeId) -> Vec<i16> {
        if let RubyVal::Userdef {
            class_sym, data, ..
        } = self.get(id)
        {
            if class_sym == b"Table" && data.len() >= 20 {
                let total = u32::from_le_bytes([data[16], data[17], data[18], data[19]]) as usize;
                let count = total.min((data.len() - 20) / 2);
                let mut res = Vec::with_capacity(count);
                for i in 0..count {
                    let off = 20 + i * 2;
                    res.push(i16::from_le_bytes([data[off], data[off + 1]]));
                }
                return res;
            }
        }
        Vec::new()
    }

    pub fn table_pack_1d(&mut self, id: NodeId, values: &[i32]) {
        if let RubyVal::Userdef {
            class_sym, data, ..
        } = self.get_mut(id)
        {
            if class_sym == b"Table" && data.len() >= 20 {
                let total = u32::from_le_bytes([data[16], data[17], data[18], data[19]]) as usize;
                let count = total.min(values.len()).min((data.len() - 20) / 2);
                for (i, &val) in values.iter().take(count).enumerate() {
                    let clamped = val.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                    let off = 20 + i * 2;
                    data[off..off + 2].copy_from_slice(&clamped.to_le_bytes());
                }
            }
        }
    }

    pub fn table_read_2d(&self, id: NodeId, x: usize, y: usize) -> Option<i16> {
        if let RubyVal::Userdef {
            class_sym, data, ..
        } = self.get(id)
        {
            if class_sym == b"Table" && data.len() >= 20 {
                let xsize = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
                let ysize = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
                if x >= xsize || y >= ysize {
                    return None;
                }
                let off = 20 + (y * xsize + x) * 2;
                if off + 2 <= data.len() {
                    return Some(i16::from_le_bytes([data[off], data[off + 1]]));
                }
            }
        }
        None
    }

    pub fn loads_all(data: &[u8]) -> CheatResult<Self> {
        let mut doc = MarshalDoc {
            roots: Vec::new(),
            nodes: Vec::new(),
        };
        let mut pos = 0;
        while pos + 2 <= data.len() {
            if data[pos] != 0x04 || data[pos + 1] != 0x08 {
                break;
            }
            let mut reader = StreamReader {
                data,
                pos: pos + 2,
                symbols: Vec::new(),
                objects: Vec::new(),
                doc: &mut doc,
            };
            let root = reader.read_object()?;
            pos = reader.pos;
            doc.roots.push(root);
        }
        Ok(doc)
    }

    pub fn dumps_all(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for &root in &self.roots {
            let mut writer = StreamWriter {
                buf: vec![0x04, 0x08],
                symbols: HashMap::new(),
                objects: HashMap::new(),
                doc: self,
            };
            writer.write_node(root);
            out.extend_from_slice(&writer.buf);
        }
        out
    }
}

struct StreamReader<'a> {
    data: &'a [u8],
    pos: usize,
    symbols: Vec<Vec<u8>>,
    objects: Vec<NodeId>,
    doc: &'a mut MarshalDoc,
}

impl<'a> StreamReader<'a> {
    fn read_byte(&mut self) -> CheatResult<u8> {
        if self.pos >= self.data.len() {
            return Err(CheatError::Marshal("Unexpected EOF".into()));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_bytes(&mut self, n: usize) -> CheatResult<Vec<u8>> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| CheatError::Marshal("Byte length overflow".into()))?;
        if end > self.data.len() {
            return Err(CheatError::Marshal("Unexpected EOF reading bytes".into()));
        }
        let res = self.data[self.pos..end].to_vec();
        self.pos = end;
        Ok(res)
    }

    fn read_nonneg_index(&mut self) -> CheatResult<usize> {
        let n = self.read_fixnum()?;
        if n < 0 {
            return Err(CheatError::Marshal(format!(
                "Negative index {n} at offset {}",
                self.pos
            )));
        }
        Ok(n as usize)
    }

    fn read_length(&mut self) -> CheatResult<usize> {
        let n = self.read_fixnum()?;
        if n < 0 {
            return Err(CheatError::Marshal(format!(
                "Negative length {n} at offset {}",
                self.pos
            )));
        }
        let u = n as usize;
        let rem = self.data.len().saturating_sub(self.pos);
        if u > rem {
            return Err(CheatError::Marshal(format!(
                "Length {u} exceeds remaining {rem} bytes"
            )));
        }
        Ok(u)
    }

    fn read_fixnum(&mut self) -> CheatResult<i64> {
        let c = self.read_byte()? as i8;
        if c == 0 {
            return Ok(0);
        }
        if c > 0 {
            if c > 4 {
                return Ok((c as i64) - 5);
            }
            let mut val: i64 = 0;
            for i in 0..(c as usize) {
                val |= (self.read_byte()? as i64) << (8 * i);
            }
            Ok(val)
        } else {
            if c < -4 {
                return Ok((c as i64) + 5);
            }
            let n = (-c) as usize;
            let mut val: i64 = -1;
            for i in 0..n {
                val &= !(0xFF << (8 * i));
                val |= (self.read_byte()? as i64) << (8 * i);
            }
            Ok(val)
        }
    }

    fn read_symbol(&mut self) -> CheatResult<Vec<u8>> {
        let t = self.read_byte()? as char;
        match t {
            ':' => {
                let n = self.read_length()?;
                let sym = self.read_bytes(n)?;
                self.symbols.push(sym.clone());
                Ok(sym)
            }
            ';' => {
                let idx_raw = self.read_fixnum()?;
                if idx_raw < 0 {
                    return Err(CheatError::Marshal(format!(
                        "Negative symbol ref {idx_raw}"
                    )));
                }
                let idx = idx_raw as usize;
                self.symbols
                    .get(idx)
                    .cloned()
                    .ok_or_else(|| CheatError::Marshal(format!("Invalid symbol ref {idx}")))
            }
            _ => Err(CheatError::Marshal(format!(
                "Expected symbol ':' or ';', got '{t}' at {}",
                self.pos - 1
            ))),
        }
    }

    fn read_object(&mut self) -> CheatResult<NodeId> {
        let t = self.read_byte()? as char;
        match t {
            '0' => Ok(self.doc.alloc(RubyVal::Nil)),
            'T' => Ok(self.doc.alloc(RubyVal::Bool(true))),
            'F' => Ok(self.doc.alloc(RubyVal::Bool(false))),
            'i' => {
                let v = self.read_fixnum()?;
                Ok(self.doc.alloc(RubyVal::Fixnum(v)))
            }
            ':' => {
                let n = self.read_length()?;
                let sym = self.read_bytes(n)?;
                self.symbols.push(sym.clone());
                Ok(self.doc.alloc(RubyVal::Symbol(sym)))
            }
            ';' => {
                let idx = self.read_nonneg_index()?;
                let sym = self
                    .symbols
                    .get(idx)
                    .cloned()
                    .ok_or_else(|| CheatError::Marshal(format!("Invalid symbol ref {idx}")))?;
                Ok(self.doc.alloc(RubyVal::Symbol(sym)))
            }
            '@' => {
                let idx = self.read_nonneg_index()?;
                self.objects
                    .get(idx)
                    .copied()
                    .ok_or_else(|| CheatError::Marshal(format!("Invalid object ref {idx}")))
            }
            'I' => {
                let inner = self.read_object()?;
                let count = self.read_length()?;
                let mut ivs = Vec::with_capacity(count);
                for _ in 0..count {
                    let k = self.read_symbol()?;
                    let v = self.read_object()?;
                    ivs.push((k, v));
                }
                match self.doc.get_mut(inner) {
                    RubyVal::String { ivars, .. }
                    | RubyVal::Userdef { ivars, .. }
                    | RubyVal::Regexp { ivars, .. } => *ivars = ivs,
                    _ => {}
                }
                Ok(inner)
            }
            '"' => {
                let n = self.read_length()?;
                let raw = self.read_bytes(n)?;
                let id = self.doc.alloc(RubyVal::String {
                    raw,
                    ivars: Vec::new(),
                });
                self.objects.push(id);
                Ok(id)
            }
            '[' => {
                let id = self.doc.alloc(RubyVal::Array(Vec::new()));
                self.objects.push(id);
                let n = self.read_length()?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(self.read_object()?);
                }
                *self.doc.get_mut(id) = RubyVal::Array(items);
                Ok(id)
            }
            '{' | '}' => {
                let has_def = t == '}';
                let id = self.doc.alloc(RubyVal::Hash {
                    pairs: Vec::new(),
                    default_val: None,
                });
                self.objects.push(id);
                let n = self.read_length()?;
                let mut pairs = Vec::with_capacity(n);
                for _ in 0..n {
                    let k = self.read_object()?;
                    let v = self.read_object()?;
                    pairs.push((k, v));
                }
                let def = if has_def {
                    Some(self.read_object()?)
                } else {
                    None
                };
                *self.doc.get_mut(id) = RubyVal::Hash {
                    pairs,
                    default_val: def,
                };
                Ok(id)
            }
            'o' => {
                let cls = self.read_symbol()?;
                let id = self.doc.alloc(RubyVal::Object {
                    class_sym: cls.clone(),
                    ivars: Vec::new(),
                });
                self.objects.push(id);
                let n = self.read_length()?;
                let mut ivars = Vec::with_capacity(n);
                for _ in 0..n {
                    let k = self.read_symbol()?;
                    let v = self.read_object()?;
                    ivars.push((k, v));
                }
                *self.doc.get_mut(id) = RubyVal::Object {
                    class_sym: cls,
                    ivars,
                };
                Ok(id)
            }
            'u' => {
                let cls = self.read_symbol()?;
                let n = self.read_length()?;
                let raw = self.read_bytes(n)?;
                let id = self.doc.alloc(RubyVal::Userdef {
                    class_sym: cls,
                    data: raw,
                    ivars: Vec::new(),
                });
                self.objects.push(id);
                Ok(id)
            }
            'U' => {
                let cls = self.read_symbol()?;
                let id = self.doc.alloc(RubyVal::Nil);
                self.objects.push(id);
                let wrapped = self.read_object()?;
                *self.doc.get_mut(id) = RubyVal::UserMarshal {
                    class_sym: cls,
                    wrapped,
                };
                Ok(id)
            }
            'S' => {
                let cls = self.read_symbol()?;
                let id = self.doc.alloc(RubyVal::Nil);
                self.objects.push(id);
                let n = self.read_length()?;
                let mut members = Vec::with_capacity(n);
                for _ in 0..n {
                    let k = self.read_symbol()?;
                    let v = self.read_object()?;
                    members.push((k, v));
                }
                *self.doc.get_mut(id) = RubyVal::Struct {
                    class_sym: cls,
                    members,
                };
                Ok(id)
            }
            'f' => {
                let n = self.read_length()?;
                let raw = self.read_bytes(n)?;
                let id = self.doc.alloc(RubyVal::Float(raw));
                self.objects.push(id);
                Ok(id)
            }
            'l' => {
                let sign = self.read_byte()? as char;
                let short_len = self.read_length()?;
                let raw = self.read_bytes(short_len * 2)?;
                let mut acc: i128 = 0;
                for (i, &b) in raw.iter().take(16).enumerate() {
                    acc |= (b as i128) << (8 * i);
                }
                if sign == '-' {
                    acc = -acc;
                }
                let id = self.doc.alloc(RubyVal::Bignum(acc));
                self.objects.push(id);
                Ok(id)
            }
            'c' => {
                let n = self.read_length()?;
                let name = self.read_bytes(n)?;
                let id = self.doc.alloc(RubyVal::Class(name));
                self.objects.push(id);
                Ok(id)
            }
            'm' => {
                let n = self.read_length()?;
                let name = self.read_bytes(n)?;
                let id = self.doc.alloc(RubyVal::Module(name));
                self.objects.push(id);
                Ok(id)
            }
            '/' => {
                let n = self.read_length()?;
                let pat = self.read_bytes(n)?;
                let opts = self.read_byte()?;
                let id = self.doc.alloc(RubyVal::Regexp {
                    pattern: pat,
                    options: opts,
                    ivars: Vec::new(),
                });
                self.objects.push(id);
                Ok(id)
            }
            'C' => {
                let cls = self.read_symbol()?;
                let inner = self.read_object()?;
                Ok(self.doc.alloc(RubyVal::Userclass {
                    class_sym: cls,
                    wrapped: inner,
                }))
            }
            'e' => {
                let mod_sym = self.read_symbol()?;
                let inner = self.read_object()?;
                Ok(self.doc.alloc(RubyVal::Extended {
                    mod_sym,
                    wrapped: inner,
                }))
            }
            _ => Err(CheatError::Marshal(format!(
                "Unsupported Ruby Marshal token '{t}' at pos {}",
                self.pos - 1
            ))),
        }
    }
}

struct StreamWriter<'a> {
    buf: Vec<u8>,
    symbols: HashMap<Vec<u8>, usize>,
    objects: HashMap<NodeId, usize>,
    doc: &'a MarshalDoc,
}

impl<'a> StreamWriter<'a> {
    fn write_fixnum(&mut self, v: i64) {
        if v == 0 {
            self.buf.push(0);
            return;
        }
        if v > 0 && v < 123 {
            self.buf.push((v + 5) as u8);
            return;
        }
        if v > -124 && v < 0 {
            self.buf.push(((v - 5) & 0xFF) as u8);
            return;
        }
        if v > 0 {
            let mut b = Vec::new();
            let mut temp = v;
            while temp > 0 {
                b.push((temp & 0xFF) as u8);
                temp >>= 8;
            }
            self.buf.push(b.len() as u8);
            self.buf.extend_from_slice(&b);
        } else {
            let mut b = Vec::new();
            let mut temp = v;
            while temp < -1 || b.is_empty() {
                b.push((temp & 0xFF) as u8);
                temp >>= 8;
                if b.len() >= 4 {
                    break;
                }
            }
            self.buf.push((-(b.len() as i8)) as u8);
            self.buf.extend_from_slice(&b);
        }
    }

    fn write_symbol(&mut self, sym: &[u8]) {
        if let Some(&idx) = self.symbols.get(sym) {
            self.buf.push(b';');
            self.write_fixnum(idx as i64);
        } else {
            let idx = self.symbols.len();
            self.symbols.insert(sym.to_vec(), idx);
            self.buf.push(b':');
            self.write_fixnum(sym.len() as i64);
            self.buf.extend_from_slice(sym);
        }
    }

    fn write_node(&mut self, id: NodeId) {
        match self.doc.get(id) {
            RubyVal::Nil => {
                self.buf.push(b'0');
                return;
            }
            RubyVal::Bool(true) => {
                self.buf.push(b'T');
                return;
            }
            RubyVal::Bool(false) => {
                self.buf.push(b'F');
                return;
            }
            RubyVal::Fixnum(v) => {
                if *v >= -(1 << 30) && *v < (1 << 30) {
                    self.buf.push(b'i');
                    self.write_fixnum(*v);
                    return;
                }
            }
            RubyVal::Symbol(sym) => {
                self.write_symbol(sym);
                return;
            }
            RubyVal::Userclass { class_sym, wrapped } => {
                self.buf.push(b'C');
                self.write_symbol(class_sym);
                self.write_node(*wrapped);
                return;
            }
            RubyVal::Extended { mod_sym, wrapped } => {
                self.buf.push(b'e');
                self.write_symbol(mod_sym);
                self.write_node(*wrapped);
                return;
            }
            _ => {}
        }

        if let Some(&obj_idx) = self.objects.get(&id) {
            self.buf.push(b'@');
            self.write_fixnum(obj_idx as i64);
            return;
        }
        let next_idx = self.objects.len();
        self.objects.insert(id, next_idx);

        match self.doc.get(id) {
            RubyVal::Bignum(v) => {
                self.buf.push(b'l');
                self.buf.push(if *v >= 0 { b'+' } else { b'-' });
                let abs_v = v.unsigned_abs();
                let bytes = abs_v.to_le_bytes();
                let mut len = bytes.len();
                while len > 2 && bytes[len - 1] == 0 && bytes[len - 2] == 0 {
                    len -= 2;
                }
                self.write_fixnum((len / 2) as i64);
                self.buf.extend_from_slice(&bytes[..len]);
            }
            RubyVal::Fixnum(v) => {
                // Overflowed 30-bit fixnum -> write as bignum
                self.buf.push(b'l');
                self.buf.push(if *v >= 0 { b'+' } else { b'-' });
                let bytes = v.unsigned_abs().to_le_bytes();
                self.write_fixnum(4);
                self.buf.extend_from_slice(&bytes);
            }
            RubyVal::String { raw, ivars } => {
                if !ivars.is_empty() {
                    self.buf.push(b'I');
                }
                self.buf.push(b'"');
                self.write_fixnum(raw.len() as i64);
                self.buf.extend_from_slice(raw);
                if !ivars.is_empty() {
                    self.write_fixnum(ivars.len() as i64);
                    for (k, v) in ivars {
                        self.write_symbol(k);
                        self.write_node(*v);
                    }
                }
            }
            RubyVal::Array(items) => {
                self.buf.push(b'[');
                self.write_fixnum(items.len() as i64);
                for &item in items {
                    self.write_node(item);
                }
            }
            RubyVal::Hash { pairs, default_val } => {
                self.buf
                    .push(if default_val.is_some() { b'}' } else { b'{' });
                self.write_fixnum(pairs.len() as i64);
                for &(k, v) in pairs {
                    self.write_node(k);
                    self.write_node(v);
                }
                if let Some(def) = default_val {
                    self.write_node(*def);
                }
            }
            RubyVal::Object { class_sym, ivars } => {
                self.buf.push(b'o');
                self.write_symbol(class_sym);
                self.write_fixnum(ivars.len() as i64);
                for (k, v) in ivars {
                    self.write_symbol(k);
                    self.write_node(*v);
                }
            }
            RubyVal::Userdef {
                class_sym,
                data,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.buf.push(b'I');
                }
                self.buf.push(b'u');
                self.write_symbol(class_sym);
                self.write_fixnum(data.len() as i64);
                self.buf.extend_from_slice(data);
                if !ivars.is_empty() {
                    self.write_fixnum(ivars.len() as i64);
                    for (k, v) in ivars {
                        self.write_symbol(k);
                        self.write_node(*v);
                    }
                }
            }
            RubyVal::UserMarshal { class_sym, wrapped } => {
                self.buf.push(b'U');
                self.write_symbol(class_sym);
                self.write_node(*wrapped);
            }
            RubyVal::Struct { class_sym, members } => {
                self.buf.push(b'S');
                self.write_symbol(class_sym);
                self.write_fixnum(members.len() as i64);
                for (k, v) in members {
                    self.write_symbol(k);
                    self.write_node(*v);
                }
            }
            RubyVal::Float(raw) => {
                self.buf.push(b'f');
                self.write_fixnum(raw.len() as i64);
                self.buf.extend_from_slice(raw);
            }
            RubyVal::Class(name) => {
                self.buf.push(b'c');
                self.write_fixnum(name.len() as i64);
                self.buf.extend_from_slice(name);
            }
            RubyVal::Module(name) => {
                self.buf.push(b'm');
                self.write_fixnum(name.len() as i64);
                self.buf.extend_from_slice(name);
            }
            RubyVal::Regexp {
                pattern,
                options,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.buf.push(b'I');
                }
                self.buf.push(b'/');
                self.write_fixnum(pattern.len() as i64);
                self.buf.extend_from_slice(pattern);
                self.buf.push(*options);
                if !ivars.is_empty() {
                    self.write_fixnum(ivars.len() as i64);
                    for (k, v) in ivars {
                        self.write_symbol(k);
                        self.write_node(*v);
                    }
                }
            }
            RubyVal::Nil
            | RubyVal::Bool(_)
            | RubyVal::Symbol(_)
            | RubyVal::Userclass { .. }
            | RubyVal::Extended { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_marshal_roundtrip_primitives_and_array() {
        let mut doc = MarshalDoc {
            roots: Vec::new(),
            nodes: Vec::new(),
        };
        let v_int = doc.alloc(RubyVal::Fixnum(123_456));
        let v_neg = doc.alloc(RubyVal::Fixnum(-42));
        let v_str = doc.alloc(RubyVal::String {
            raw: "測試字串".as_bytes().to_vec(),
            ivars: Vec::new(),
        });
        let v_arr = doc.alloc(RubyVal::Array(vec![v_int, v_neg, v_str]));
        doc.roots.push(v_arr);
        let bytes = doc.dumps_all();

        let doc2 = MarshalDoc::loads_all(&bytes).expect("roundtrip load");
        assert_eq!(doc2.roots.len(), 1);
        match doc2.get(doc2.roots[0]) {
            RubyVal::Array(items) => {
                assert_eq!(items.len(), 3);
                assert!(matches!(doc2.get(items[0]), RubyVal::Fixnum(123_456)));
                assert!(matches!(doc2.get(items[1]), RubyVal::Fixnum(-42)));
                assert_eq!(doc2.as_string(items[2]), "測試字串");
            }
            other => panic!("Expected Array, got {other:?}"),
        }
    }

    #[test]
    fn ruby_marshal_rejects_negative_length_without_oom() {
        // Header 4.8 + Array '[' + Fixnum -1 (encoded as -6i8 = 0xFA)
        let bad = [0x04u8, 0x08, b'[', 0xFA];
        let err = MarshalDoc::loads_all(&bad).err();
        assert!(err.is_some());
    }
}
