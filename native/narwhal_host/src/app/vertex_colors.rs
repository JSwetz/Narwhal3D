// SPDX-License-Identifier: GPL-3.0-or-later
//! ComputeVertexColors (#1948): each vertex of the selected meshes takes the colour the
//! mesh's image texture has at its texture coordinates, as ONE Undo step. Only the stored
//! vertex colours change.
//!
//! The image is the bitmap texture of the mesh's render material (its own or its layer's),
//! embedded in the document.
//!
//! OURS: u runs from left to right and v from bottom to top. A colour is blended from the
//! four nearest pixels, so the middle of a pixel gives that pixel exactly; beyond 0 to 1 the
//! image repeats, and its borders are not blended with the opposite side. Transparency is
//! left out, and said so. Vertex colours are not drawn in the viewports yet.
//! Not implemented yet, and refused by name: images that are only linked, other formats than
//! PNG and JPEG, and textures with a placement of their own.
use super::meshcmds::Edit;
use super::App;
use crate::document::decode_image;
use narwhal_host_document as hd;

pub(super) const NAME: &str = "ComputeVertexColors";

/// The pixels around the place `t` (0 to 1, repeated) of a row of `n`, and how much the
/// second one counts.
fn around(t: f64, n: u32) -> (usize, usize, f64) {
    // 1 is the far border, not the start of the next repeat.
    let t = if (0.0..=1.0).contains(&t) {
        t
    } else {
        t - t.floor()
    };
    let last = f64::from(n - 1);
    let x = (t * f64::from(n) - 0.5).clamp(0.0, last);
    let first = x.floor();
    (first as usize, (first + 1.0).min(last) as usize, x - first)
}

/// The colour of the image (`size` pixels, RGBA rows, the top one first) at (u, v).
fn color_at([w, h]: [u32; 2], rgba: &[u8], [u, v]: [f64; 2]) -> [u8; 3] {
    let (x0, x1, s) = around(u, w);
    // The first row is the top of the image, where v is 1.
    let (y0, y1, t) = around(v, h);
    let pixel = |x: usize, y: usize, c: usize| {
        let row = h as usize - 1 - y;
        f64::from(rgba[4 * (row * w as usize + x) + c])
    };
    let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
    [0, 1, 2].map(|c| {
        let low = mix(pixel(x0, y0, c), pixel(x1, y0, c), s);
        let high = mix(pixel(x0, y1, c), pixel(x1, y1, c), s);
        mix(low, high, t).round() as u8
    })
}

impl App {
    /// ComputeVertexColors on one mesh.
    pub(super) fn colored_mesh(doc: &hd::Document, id: hd::Id, name: &str) -> Result<Edit, String> {
        let no = |why: &str| format!("'{name}' {why}; not changed");
        let err = |e: hd::Error| format!("'{name}': {}; not changed", e.message().trim());
        let at = doc.mesh_texture_coordinates(id).map_err(err)?;
        if at.is_empty() {
            return Err(no("has no texture coordinates"));
        }
        if !at.iter().flatten().all(|t| t.is_finite()) {
            return Err(no("has texture coordinates that are not numbers"));
        }
        let texture = doc.texture_image(id).map_err(err)?;
        let texture = texture.ok_or_else(|| no("has no image texture"))?;
        let file = texture.name;
        if texture.placed {
            return Err(no(&format!(
                "has the texture \"{file}\" with a placement of its own (not implemented yet)"
            )));
        }
        let bytes = texture.bytes.ok_or_else(|| {
            no(&format!(
                "has the image \"{file}\", which is not embedded in the document (linked \
                 images are not implemented yet)"
            ))
        })?;
        let (w, h, rgba) = decode_image(bytes).map_err(|e| {
            no(&format!(
                "has the image \"{file}\", which can't be read: {e}"
            ))
        })?;
        if w == 0 || h == 0 {
            return Err(no(&format!("has the empty image \"{file}\"")));
        }
        let colors: Vec<[u8; 3]> = at.iter().map(|t| color_at([w, h], &rgba, *t)).collect();
        let mesh = doc.geometry_archive(id).map_err(err)?;
        if hd::build::mesh_vertex_colors(&mesh).map_err(err)? == colors {
            return Ok(Edit::Unchanged(no("has these vertex colours already")));
        }
        let clear = rgba.chunks_exact(4).any(|p| p[3] < 255);
        Ok(Edit::Changed {
            line: format!(
                "coloured {} vertices of '{name}' from \"{file}\"{}",
                colors.len(),
                if clear {
                    "; the image's transparency was left out"
                } else {
                    ""
                }
            ),
            archive: hd::build::mesh_with_vertex_colors(&mesh, &colors).map_err(err)?,
            shown: None,
        })
    }
}

#[cfg(test)]
#[path = "vertex_colors_tests.rs"]
mod tests;
