#version 450
layout(set=0, binding=0) uniform sampler2D u_tex;
layout(location=0) in vec2 v_uv;
layout(location=1) in vec4 v_color;
layout(location=0) out vec4 out_color;
layout(push_constant) uniform Push {
    mat4 mvp;
    vec2 texel;
    uint kind;
    uint tex_flags;
} pc;
vec4 sample_tex(vec2 uv) {
    vec2 t = uv;
    if ((pc.tex_flags & 2u) != 0u) t.y = 1.0 - t.y;
    return texture(u_tex, t);
}
void main() {
    if (pc.kind == 0u) {
        if ((pc.tex_flags & 1u) == 0u) {
            out_color = v_color;
        } else {
            out_color = sample_tex(v_uv) * v_color;
        }
        return;
    }
    float w0 = pc.kind == 1u ? 0.25 : 0.20;
    float wd = pc.kind == 1u ? 0.1875 : 0.10;
    vec2 d = pc.texel;
    vec4 c = sample_tex(v_uv) * w0;
    c += sample_tex(v_uv + vec2( d.x,  d.y)) * wd;
    c += sample_tex(v_uv + vec2(-d.x,  d.y)) * wd;
    c += sample_tex(v_uv + vec2( d.x, -d.y)) * wd;
    c += sample_tex(v_uv + vec2(-d.x, -d.y)) * wd;
    if (pc.kind == 2u) {
        c += sample_tex(v_uv + vec2( d.x, 0.0)) * 0.10;
        c += sample_tex(v_uv + vec2(-d.x, 0.0)) * 0.10;
        c += sample_tex(v_uv + vec2(0.0,  d.y)) * 0.10;
        c += sample_tex(v_uv + vec2(0.0, -d.y)) * 0.10;
    }
    out_color = c;
}
