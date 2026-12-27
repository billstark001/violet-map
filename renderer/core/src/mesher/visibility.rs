//! Six-by-six connectivity of faces through non-occluding cells. A pair of
//! boundaries can share several disconnected passages, so union the bits.

const fn connections(faces: u64) -> u64 {
    let mut mask = 0;
    let mut from = 0;
    while from < 6 {
        if faces & (1 << from) != 0 {
            mask |= (faces & !(1 << from)) << (6 * from);
        }
        from += 1;
    }
    mask
}

pub(super) const ALL: u64 = connections(0b11_1111);

/// One bit per open X coordinate, in YZ row order. Flood whole horizontal
/// runs at once. A run may touch multiple disjoint runs in the next row.
pub(super) fn mask(mut open: [u16; 256]) -> u64 {
    if open == [u16::MAX; 256] {
        return ALL;
    }
    let mut mask = 0;
    let mut stack = Vec::new();
    for seed in 0..256 {
        while open[seed] != 0 {
            let mut faces = 0;
            stack.push((seed, 1u16 << open[seed].trailing_zeros()));
            while let Some((row, incoming)) = stack.pop() {
                let available = open[row];
                let mut run = available & incoming;
                if run == 0 {
                    continue;
                }
                loop {
                    let expanded = (run | run << 1 | run >> 1) & available;
                    if expanded == run {
                        break;
                    }
                    run = expanded;
                }
                open[row] &= !run;
                faces |= u64::from(run & 1) << 4 | u64::from(run >> 15) << 5;
                for (axis, stride) in [16, 1].into_iter().enumerate() {
                    let at = (row / stride) & 15;
                    if at == 0 {
                        faces |= 1 << (2 * axis);
                    } else if open[row - stride] & run != 0 {
                        stack.push((row - stride, run));
                    }
                    if at == 15 {
                        faces |= 2 << (2 * axis);
                    } else if open[row + stride] & run != 0 {
                        stack.push((row + stride, run));
                    }
                }
                if faces == 63 {
                    return ALL;
                }
            }
            mask |= connections(faces);
            if mask == ALL {
                return ALL;
            }
        }
    }
    mask
}

#[cfg(test)]
fn voxel_reference(mut visited: [bool; 4096]) -> u64 {
    if !visited.contains(&true) {
        return ALL;
    }
    let mut mask = 0;
    let mut queue = [0u16; 4096];
    for seed in 0..4096 {
        if visited[seed] {
            continue;
        }
        let mut faces = 0;
        let (mut head, mut tail) = (0, 1);
        visited[seed] = true;
        queue[0] = seed as u16;
        while head < tail {
            let i = queue[head] as usize;
            head += 1;
            // Y, Z, X gives down/up, north/south, west/east.
            for (axis, stride) in [256, 16, 1].into_iter().enumerate() {
                let at = (i / stride) & 15;
                for side in 0..2 {
                    if at == side * 15 {
                        faces |= 1 << (2 * axis + side);
                    } else {
                        let j = if side == 0 { i - stride } else { i + stride };
                        if !visited[j] {
                            visited[j] = true;
                            queue[tail] = j as u16;
                            tail += 1;
                        }
                    }
                }
            }
        }
        mask |= connections(faces);
        if mask == ALL {
            break;
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disjoint_tunnels_do_not_carry_into_other_face_pairs() {
        assert_eq!(mask([0; 256]), 0);
        assert_eq!(mask([u16::MAX; 256]).count_ones(), 30);
        let mut open = [0; 256];
        for i in [1, 3] {
            open[16 * i + i] = u16::MAX;
        }
        assert_eq!(mask(open), (1 << 29) | (1 << 34));
    }

    #[test]
    fn row_flood_matches_voxel_flood_at_varying_densities() {
        let mut seed = 7351u32;
        for density in 0..=100 {
            let mut open = [0u16; 256];
            let solid = std::array::from_fn(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let pass = seed % 100 < density;
                open[i / 16] |= u16::from(pass) << (i % 16);
                !pass
            });
            assert_eq!(mask(open), voxel_reference(solid), "density {density}");
        }
    }
}
