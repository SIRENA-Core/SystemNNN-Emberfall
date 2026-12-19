// Effect opcodes are the PC effect IDs unless several kinds of drawing
// share a low-level primitive. An effect never samples an absent texture.
fn valid_effect(flags: i32, has_texture: bool, has_detail: bool) -> bool {
    let binding = match flags {
        5 | 6 | 15 | 31 | 32 | 33 | 50 | 74 | 100 | 128 | 129 => (false, false),
        7 | 8 | 13 | 22 | 23 | 24 | 26 | 28 | 29 | 43 | 51 | 83 | 85 | 135 => (false, true),
        1 | 2 | 3 | 36 | 37 | 41 | 42 | 56 | 64 | 71 | 72 | 76 | 90 | 102 | 110 | 112 | 124 | 127 | 130
        | 131 => (true, false),
        4 | 9 | 40 | 48 | 60 | 67 | 69 | 78 | 80 | 81 | 82 | 86 | 91 | 92 | 93 | 96 | 97 | 101 | 105
        | 107 | 120 | 121 | 122 | 123 | 136 | 139 | 140 => (true, true),
        _ => return false,
    };
    binding == (has_texture, has_detail)
}
