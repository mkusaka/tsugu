#include <metal_stdlib>
using namespace metal;

// Read an IEEE half without assuming 4-byte alignment in GGUF blocks.
inline float scale16(device const uchar *p) {
    return float(as_type<half>(ushort(p[0] | (ushort(p[1]) << 8))));
}

// Each SIMD group computes a single row for a single token. Weights stay
// compressed on the GPU and are decoded in registers.
kernel void project(device const uchar *weights [[buffer(0)]],
                    device const float *input [[buffer(1)]],
                    device float *output [[buffer(2)]],
                    constant uint4 &shape [[buffer(3)]],
                    uint3 group [[threadgroup_position_in_grid]],
                    uint lane [[thread_index_in_threadgroup]]) {
    const uint kind=shape.x, cols=shape.y, rows=shape.z;
    device const uchar *row=weights+group.x*shape.w;
    device const float *x=input+group.y*cols;
    float total=0;
    for (uint i=lane; i<cols; i+=32) {
        float value=0;
        if (kind==8) {
            device const uchar *b=row+34*(i/32);
            value=scale16(b)*float(as_type<char>(b[2+lane]));
        } else if (kind==6) {
            device const uchar *b=row+22*(i/32);
            uint lo=(b[6+lane%16]>>(4*(lane/16)))&15;
            uint hi=(b[2+lane/8]>>(lane%8))&1;
            value=scale16(b)*(float(lo+16*hi)-16.0f);
        } else if (kind==14) {
            device const uchar *b=row+210*(i/256);
            uint g=(i/16)%16;
            uint lo=(b[64*(g/8)+16*(g%4)+i%16]>>(4*((g/4)%2)))&15;
            uint hi=(b[128+32*(g/8)+lane]>>(2*((g/2)%4)))&3;
            value=scale16(b+208)*float(as_type<char>(b[192+g]))*(float(lo+16*hi)-32.0f);
        } else {
            uint stride=kind==13?176:144;
            device const uchar *b=row+stride*(i/256);
            device const uchar *s=b+4;
            uint g=(i/32)%8;
            uint d=g<4?(s[g]&63):((s[g+4]&15)|((s[g-4]>>6)<<4));
            uint m=g<4?(s[g+4]&63):((s[g+4]>>4)|((s[g]>>6)<<4));
            uint lo=(b[stride-128+32*(g/2)+lane]>>(4*(g%2)))&15;
            uint hi=kind==13?((b[16+lane]>>g)&1):0;
            value=scale16(b)*float(d)*float(lo+16*hi)-scale16(b+2)*float(m);
        }
        total+=x[i]*value;
    }
    float result=simd_sum(total);
    if (lane==0) output[group.y*rows+group.x]=result;
}
