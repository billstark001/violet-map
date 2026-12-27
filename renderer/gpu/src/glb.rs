//! GPU-independent GLB accessor decoding and scene transforms.
use anyhow::{Context, Result, bail, ensure};
use glam::{Mat4, Quat, Vec3};
use serde_json::Value;

pub(crate) fn field<const N: usize>(value: &Value, default: [f32; N]) -> Result<[f32; N]> {
    if value.is_null() {
        return Ok(default);
    }
    let numbers = value.as_array().context("expected a vector")?;
    ensure!(numbers.len() == N, "wrong vector length");
    let mut out = default;
    for (dst, src) in out.iter_mut().zip(numbers) {
        *dst = src.as_f64().context("invalid vector component")? as f32;
        ensure!(dst.is_finite(), "nonfinite vector component");
    }
    Ok(out)
}
pub(crate) fn index(v: &Value) -> Result<usize> {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .context("invalid GLB integer")
}
pub(crate) fn optional(v: &Value, fallback: usize) -> Result<usize> {
    if v.is_null() { Ok(fallback) } else { index(v) }
}
fn range(data: &[u8], offset: usize, length: usize) -> Result<&[u8]> {
    data.get(offset..offset.checked_add(length).context("GLB length overflow")?)
        .context("truncated GLB data")
}
fn u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}
pub(crate) struct Model<'a> {
    pub(crate) doc: Value,
    bin: &'a [u8],
}
impl<'a> Model<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self> {
        ensure!(
            bytes.len() >= 28
                && &bytes[..4] == b"glTF"
                && u32_le(&bytes[4..]) == 2
                && u32_le(&bytes[8..]) as usize == bytes.len()
                && &bytes[16..20] == b"JSON",
            "expected GLB 2.0"
        );
        let json = range(bytes, 20, u32_le(&bytes[12..]) as usize)?;
        let header = range(bytes, 20 + json.len(), 8)?;
        ensure!(&header[4..] == b"BIN\0", "missing GLB binary chunk");
        let bin = range(bytes, 28 + json.len(), u32_le(header) as usize)?;
        let doc: Value = serde_json::from_slice(json)?;
        ensure!(
            doc["buffers"][0]["uri"].is_null() && doc["buffers"][1].is_null(),
            "only embedded GLB is supported"
        );
        Ok(Self { doc, bin })
    }
    fn read(
        &self,
        spec: &Value,
        count: usize,
        kind: usize,
        components: usize,
        norm: bool,
        mut emit: impl FnMut(usize, [f32; 4]) -> Result<()>,
    ) -> Result<()> {
        let view = &self.doc["bufferViews"][index(&spec["bufferView"])?];
        ensure!(index(&view["buffer"])? == 0, "invalid GLB buffer");
        let data = range(
            self.bin,
            optional(&view["byteOffset"], 0)?,
            index(&view["byteLength"])?,
        )?;
        let width = match kind {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => bail!("unsupported GLB component type"),
        };
        let size = width * components;
        let stride = optional(&view["byteStride"], size)?;
        let offset = optional(&spec["byteOffset"], 0)?;
        ensure!(
            stride >= size
                && offset <= data.len()
                && (count == 0
                    || (count - 1)
                        .checked_mul(stride)
                        .and_then(|n| n.checked_add(size))
                        .is_some_and(|n| n <= data.len() - offset)),
            "invalid GLB accessor bounds"
        );
        for i in 0..count {
            let mut value = [0.; 4];
            for (c, out) in value[..components].iter_mut().enumerate() {
                let x = &data[offset + i * stride + c * width..];
                let (raw, scale) = match kind {
                    5120 => (x[0] as i8 as f32, 127.),
                    5121 => (x[0] as f32, 255.),
                    5122 => (i16::from_le_bytes([x[0], x[1]]) as f32, 32767.),
                    5123 => (u16::from_le_bytes([x[0], x[1]]) as f32, 65535.),
                    5125 => (u32_le(x) as f32, 4294967295.),
                    _ => (f32::from_bits(u32_le(x)), 1.),
                };
                ensure!(raw.is_finite(), "nonfinite GLB accessor");
                *out = if norm { (raw / scale).max(-1.) } else { raw };
            }
            emit(i, value)?;
        }
        Ok(())
    }
    pub(crate) fn accessor(&self, id: &Value) -> Result<(&Value, usize)> {
        let spec = &self.doc["accessors"][index(id)?];
        Ok((spec, index(&spec["count"])?))
    }
    pub(crate) fn attribute(
        &self,
        id: &Value,
        expected: usize,
        mut emit: impl FnMut(usize, [f32; 4], usize) -> Result<()>,
    ) -> Result<()> {
        let (spec, count) = self.accessor(id)?;
        ensure!(count == expected, "inconsistent GLB attributes");
        let components = match spec["type"].as_str() {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            _ => bail!("invalid GLB attribute shape"),
        };
        let kind = index(&spec["componentType"])?;
        let norm = spec["normalized"] == true;
        if !spec["bufferView"].is_null() {
            self.read(spec, count, kind, components, norm, |i, v| {
                emit(i, v, components)
            })?;
        } else {
            for i in 0..count {
                emit(i, [0.; 4], components)?
            }
        }
        let sparse = &spec["sparse"];
        if !sparse.is_null() {
            let n = index(&sparse["count"])?;
            ensure!(n <= count, "oversized GLB sparse accessor");
            let mut targets = Vec::with_capacity(n);
            let ids = &sparse["indices"];
            self.read(ids, n, index(&ids["componentType"])?, 1, false, |_, v| {
                let i = v[0] as usize;
                ensure!(i < count, "invalid GLB sparse index");
                targets.push(i);
                Ok(())
            })?;
            self.read(&sparse["values"], n, kind, components, norm, |i, v| {
                emit(targets[i], v, components)
            })?;
        }
        Ok(())
    }
}

pub(crate) fn transform(node: &Value) -> Result<Mat4> {
    if !node["matrix"].is_null() {
        return Ok(Mat4::from_cols_array(&field(&node["matrix"], [0.; 16])?));
    }
    let q = Quat::from_array(field(&node["rotation"], [0., 0., 0., 1.])?);
    ensure!(q.length_squared() > 1e-10, "invalid GLB rotation");
    Ok(Mat4::from_scale_rotation_translation(
        Vec3::from(field(&node["scale"], [1.; 3])?),
        q.normalize(),
        Vec3::from(field(&node["translation"], [0.; 3])?),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn interleaved_sparse_and_normalized() {
        let model = Model {
            doc: json!({
                "accessors":[{"bufferView":0,"byteOffset":1,"componentType":5121,"type":"VEC2","normalized":true,"count":2,
                   "sparse":{"count":1,"indices":{"bufferView":1,"componentType":5121},"values":{"bufferView":2}}}],
                "bufferViews":[{"buffer":0,"byteLength":8,"byteStride":4},{"buffer":0,"byteOffset":8,"byteLength":1},{"buffer":0,"byteOffset":9,"byteLength":2}]
            }),
            bin: &[5, 0, 255, 6, 7, 50, 100, 8, 1, 255, 0],
        };
        let mut uv = Vec::new();
        model
            .attribute(&json!(0), 2, |i, v, _| {
                if i == uv.len() {
                    uv.push([v[0], v[1]])
                } else {
                    uv[i] = [v[0], v[1]]
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(uv, [[0., 1.], [1., 0.]]);
    }
    #[test]
    fn transforms_and_truncation() {
        let m = transform(&json!({"scale":[2,3,4],"translation":[20,30,40]})).unwrap();
        assert_eq!(m.transform_point3(Vec3::ONE), Vec3::new(22., 33., 44.));
        assert!(Model::parse(b"invalid").is_err());
        assert!(range(&[0; 4], usize::MAX, 4).is_err());
    }
}
