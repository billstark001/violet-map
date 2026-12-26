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

pub(super) fn mask(mut visited: [bool; 4096]) -> u64 {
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
        assert_eq!(mask([true; 4096]), 0);
        assert_eq!(mask([false; 4096]).count_ones(), 30);
        let mut solid = [true; 4096];
        for i in [1, 3] {
            let start = 256 * i + 16 * i;
            solid[start..start + 16].fill(false);
        }
        assert_eq!(mask(solid), (1 << 29) | (1 << 34));
    }
}
