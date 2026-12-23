precision highp float;
#define UNIFORMARRAY_SIZE 16
uniform vec4 frag[UNIFORMARRAY_SIZE];
uniform vec2 viewSize;

attribute vec2 vertex;
attribute vec2 tcoord;

// Every transform a fragment needs is affine, so it is done here per vertex
// and interpolated: on small tile GPUs (PowerVR SGX) a highp matrix product
// per pixel costs more than the whole rest of a fill.
varying vec2 ftcoord;
varying vec2 fpos;
varying vec2 vpaint;
varying vec2 vscissor;
varying vec2 vedge;
varying float vgrad;
varying float vnoise;

void main(void) {
    vec3 p = vec3(vertex, 1.0);
    ftcoord = tcoord;
    fpos = vertex;
#if SCISSOR > 0
    vscissor = (mat3(frag[0].xyz, frag[1].xyz, frag[2].xyz) * p).xy;
#if SCISSOR == 1
    vscissor *= frag[8].zw;
#endif
#endif
    vpaint = (mat3(frag[3].xyz, frag[4].xyz, frag[5].xyz) * p).xy;
#if SELECT_SHADER == 1
    vpaint /= frag[9].xy;
#elif defined(GRADIENT_LINEAR)
    vgrad = (vpaint.y - frag[9].y) / frag[9].w + 0.5;
#elif defined(GRADIENT_CIRCLE)
    vpaint /= frag[9].w;
#endif
    vnoise = dot(vertex, vec2(0.06711056, 0.00583715));
    vedge = vec2((tcoord.x * 2.0 - 1.0) * frag[10].x, tcoord.y);

    gl_Position = vec4(2.0 * vertex.x / viewSize.x - 1.0, 1.0 - 2.0 * vertex.y / viewSize.y, 0, 1);
}
