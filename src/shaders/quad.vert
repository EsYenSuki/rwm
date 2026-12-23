#version 450
layout(location=0) in vec2 a_pos;
layout(location=1) in vec2 a_uv;
layout(location=2) in vec4 a_color;
layout(push_constant) uniform Push {
    mat4 mvp;
    vec2 texel;
    uint kind;
    uint tex_flags;
} pc;
layout(location=0) out vec2 v_uv;
layout(location=1) out vec4 v_color;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    gl_Position = pc.mvp * vec4(a_pos, 0.0, 1.0);
}
