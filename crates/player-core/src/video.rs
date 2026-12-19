use std::{marker::PhantomData, mem::MaybeUninit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMatrix {
    Bt601,
    Bt709,
}

/// 单个 8 位分量的借用视图。起点是最低内存地址，负步长时首行在高地址端。
/// 行间填充可能未初始化，故不提供整面字节切片。仅在渲染边界使用指针。
#[derive(Clone, Copy, Debug)]
pub struct Plane<'a> {
    base: *const u8,
    stride: i32,
    width: u32,
    height: u32,
    storage: PhantomData<&'a [MaybeUninit<u8>]>,
}

impl<'a> Plane<'a> {
    pub fn new(bytes: &'a [u8], stride: i32, width: u32, height: u32) -> Option<Self> {
        Self::checked(bytes.as_ptr(), bytes.len(), stride, width, height)
    }

    /// # Safety
    /// 调用方须保证每行前 width 字节可读且已初始化，行间填充可以未初始化。
    #[allow(unsafe_code)]
    pub unsafe fn from_storage(
        bytes: &'a [MaybeUninit<u8>],
        stride: i32,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        Self::checked(bytes.as_ptr().cast(), bytes.len(), stride, width, height)
    }

    fn checked(base: *const u8, len: usize, stride: i32, width: u32, height: u32) -> Option<Self> {
        let pitch = stride.checked_abs()? as u32;
        if width == 0 || height == 0 || width > pitch {
            return None;
        }
        let needed = (height as usize - 1)
            .checked_mul(pitch as usize)?
            .checked_add(width as usize)?;
        (needed <= len).then_some(Self {
            base,
            stride,
            width,
            height,
            storage: PhantomData,
        })
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.base
    }
    pub fn stride(&self) -> i32 {
        self.stride
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn row_ptr(&self, y: u32) -> Option<*const u8> {
        if y >= self.height {
            return None;
        }
        let index = if self.stride < 0 {
            self.height - 1 - y
        } else {
            y
        };
        Some(
            self.base
                .wrapping_add(index as usize * self.stride.unsigned_abs() as usize),
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Yuv420<'a> {
    pub width: u32,
    pub height: u32,
    pub planes: [Plane<'a>; 3],
    pub matrix: ColorMatrix,
    pub full_range: bool,
    /// 像素宽高比，未知时由输入层设置为 1:1。
    pub sar: [u32; 2],
}

impl Yuv420<'_> {
    pub fn validate(&self) -> bool {
        let [y, u, v] = self.planes;
        !self.sar.contains(&0)
            && (y.width, y.height) == (self.width, self.height)
            && [u, v]
                .iter()
                .all(|p| (p.width, p.height) == (self.width.div_ceil(2), self.height.div_ceil(2)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_pitch_and_short_final_row() {
        let data = [0; 19];
        let plane = Plane::new(&data, -8, 3, 3).unwrap();
        assert_eq!(plane.row_ptr(0), Some(data[16..].as_ptr()));
        assert_eq!(plane.row_ptr(2), Some(data.as_ptr()));
        assert_eq!(plane.row_ptr(3), None);
        assert!(Plane::new(&data[..18], 8, 3, 3).is_none());
        assert!(Plane::new(&data, i32::MIN, 2, 1).is_none());
        assert!(Plane::new(&data, 2, 3, 2).is_none());
        assert!(Plane::new(&data, 3, 3, 0).is_none());
    }

    #[test]
    fn odd_chroma_extents() {
        let y = Plane::new(&[0; 15], 5, 5, 3).unwrap();
        let uv = Plane::new(&[128; 6], 3, 3, 2).unwrap();
        let mut view = Yuv420 {
            width: 5,
            height: 3,
            planes: [y, uv, uv],
            matrix: ColorMatrix::Bt709,
            full_range: false,
            sar: [1, 1],
        };
        assert!(view.validate());
        view.sar[1] = 0;
        assert!(!view.validate());
        view.sar[1] = 1;
        view.planes[1] = y;
        assert!(!view.validate());
    }
}
