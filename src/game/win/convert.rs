//! Screen colours to the encoder's (NV12, BT.709, 16 to 235) and back, scaled
//! on the way. The same few instructions on every card and in software, where
//! the video processors of the makers differ in colours and edges.
use super::{
    gpu::Gpu,
    nv12::{Nv12, Target, View, whole},
};
use anyhow::{Context as _, Result, anyhow};
use windows::{
    Win32::Graphics::{
        Direct3D::{Fxc::D3DCompile, *},
        Direct3D11::*,
    },
    core::{PCSTR, s},
};

const SHADERS: &str = "
Texture2D a : register(t0);
Texture2D<float2> b : register(t1);
SamplerState smooth : register(s0);
struct V { float4 at : SV_Position; float2 uv : TEXCOORD; };
V vertex(uint i : SV_VertexID) {
    V v;
    v.uv = float2((i << 1) & 2, i & 2);
    v.at = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}
float luma(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }
float bright(V v) : SV_Target {
    return (16 + 219 * luma(a.Sample(smooth, v.uv).rgb)) / 255;
}
float2 colour(V v) : SV_Target {
    float3 c = a.Sample(smooth, v.uv).rgb;
    return (128 + 224 * float2((c.b - luma(c)) / 1.8556, (c.r - luma(c)) / 1.5748)) / 255;
}
float4 screen(V v) : SV_Target {
    float y = (a.Sample(smooth, v.uv).r * 255 - 16) / 219;
    float2 c = (b.Sample(smooth, v.uv) * 255 - 128) / 224;
    return float4(y + 1.5748 * c.y, y - 0.187324 * c.x - 0.468124 * c.y, y + 1.8556 * c.x, 1);
}";

pub struct Convert {
    vertex: ID3D11VertexShader,
    bright: ID3D11PixelShader,
    colour: ID3D11PixelShader,
    screen: ID3D11PixelShader,
    smooth: ID3D11SamplerState,
}

fn compile(entry: PCSTR, model: PCSTR) -> Result<Vec<u8>> {
    let (mut code, mut errors) = (None, None);
    unsafe {
        let done = D3DCompile(
            SHADERS.as_ptr().cast(),
            SHADERS.len(),
            None,
            None,
            None,
            entry,
            model,
            0,
            0,
            &mut code,
            Some(&mut errors),
        );
        let bytes = |blob: ID3DBlob| {
            let start = blob.GetBufferPointer().cast::<u8>();
            std::slice::from_raw_parts(start, blob.GetBufferSize()).to_vec()
        };
        let text = errors.map(|e| String::from_utf8_lossy(&bytes(e)).into_owned());
        done.map_err(|e| anyhow!("Shader: {e} {}", text.unwrap_or_default()))?;
        code.map(bytes).context("No shader")
    }
}

impl Convert {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let pixel = |entry| -> Result<ID3D11PixelShader> {
            let (code, mut made) = (compile(entry, s!("ps_4_0"))?, None);
            unsafe { gpu.device.CreatePixelShader(&code, None, Some(&mut made))? };
            made.context("No shader")
        };
        let (mut vertex, mut smooth) = (None, None);
        let sampler = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ..Default::default()
        };
        unsafe {
            let code = compile(s!("vertex"), s!("vs_4_0"))?;
            gpu.device
                .CreateVertexShader(&code, None, Some(&mut vertex))?;
            gpu.device.CreateSamplerState(&sampler, Some(&mut smooth))?;
        }
        Ok(Self {
            vertex: vertex.context("No shader")?,
            bright: pixel(s!("bright"))?,
            colour: pixel(s!("colour"))?,
            screen: pixel(s!("screen"))?,
            smooth: smooth.context("No sampler")?,
        })
    }

    fn draw(
        &self,
        gpu: &Gpu,
        shader: &ID3D11PixelShader,
        from: &[Option<View>],
        to: &Target,
        at: D3D11_VIEWPORT,
    ) {
        let context = &gpu.context;
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            context.RSSetViewports(Some(&[at]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(shader, None);
            context.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
            context.PSSetShaderResources(0, Some(from));
            context.Draw(3, 0);
            // Whoever uses these textures next must not find them still in use here.
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(None, None);
        }
    }

    pub fn encode(&self, gpu: &Gpu, from: &View, to: &Nv12) {
        let (width, height) = to.size;
        let from = [Some(from.clone())];
        self.draw(
            gpu,
            &self.bright,
            &from,
            &to.targets.0,
            whole(width, height),
        );
        let half = whole(width / 2, height / 2);
        self.draw(gpu, &self.colour, &from, &to.targets.1, half);
    }

    pub fn screen(&self, gpu: &Gpu, from: &Nv12, to: &Target, at: D3D11_VIEWPORT) {
        let views = [Some(from.views.0.clone()), Some(from.views.1.clone())];
        self.draw(gpu, &self.screen, &views, to, at);
    }
}
