const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
fn change(code: u8, index: &mut usize) -> i32 {
    let step = STEPS[*index];
    let mut change = step >> 3;
    for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
        if code & bit != 0 {
            change += part;
        }
    }
    *index = match code & 7 {
        0..4 => index.saturating_sub(1),
        large => (*index + usize::from(large - 3) * 2).min(88),
    };
    if code & 8 != 0 { -change } else { change }
}
fn adpcm(samples: &[i16], index: &mut [usize; 2]) -> Vec<u8> {
    let mut data = Vec::with_capacity(1024);
    let mut now = [i32::from(samples[0]), i32::from(samples[1])];
    for channel in 0..2 {
        data.extend((now[channel] as i16).to_le_bytes());
        data.extend([index[channel] as u8, 0]);
    }
    for group in samples[2..].chunks_exact(16) {
        for channel in 0..2 {
            for pair in 0..4 {
                let mut code = |at: usize| {
                    let away = i32::from(group[at * 2 + channel]) - now[channel];
                    let steps = (away.abs() * 4 / STEPS[index[channel]]).min(7) as u8;
                    let code = steps | u8::from(away < 0) << 3;
                    now[channel] = (now[channel] + change(code, &mut index[channel]))
                        .clamp(i16::MIN.into(), i16::MAX.into());
                    code
                };
                data.push(code(pair * 2) | code(pair * 2 + 1) << 4);
            }
        }
    }
    data
}
fn main(){ use std::io::Write;
 let n=1017*200; let s:Vec<i16>=(0..n).flat_map(|i|{let t=i as f32/22050.0*std::f32::consts::TAU;[((t*440.0).sin()*9000.0) as i16,((t*660.0).sin()*5000.0) as i16]}).collect();
 let mut ix=[0;2]; let d:Vec<u8>=s.chunks_exact(2034).flat_map(|p|adpcm(p,&mut ix)).collect();
 let mut f=std::fs::File::create("a.wav").unwrap(); let l=d.len() as u32;
 f.write_all(b"RIFF").unwrap(); f.write_all(&(40+l).to_le_bytes()).unwrap(); f.write_all(b"WAVEfmt ").unwrap(); f.write_all(&20u32.to_le_bytes()).unwrap();
 for v in [0x11u16,2]{f.write_all(&v.to_le_bytes()).unwrap();} for v in [22050u32,22311]{f.write_all(&v.to_le_bytes()).unwrap();} for v in [1024u16,4,2,1017]{f.write_all(&v.to_le_bytes()).unwrap();}
 f.write_all(b"data").unwrap(); f.write_all(&l.to_le_bytes()).unwrap(); f.write_all(&d).unwrap();
 std::fs::write("ref.raw", s.iter().flat_map(|v|v.to_le_bytes()).collect::<Vec<u8>>()).unwrap(); }
