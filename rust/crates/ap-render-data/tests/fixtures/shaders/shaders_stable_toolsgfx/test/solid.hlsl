#include "Include/Tint.hlsl"
#if !TOOLSGFX || !USING_HLSL || !IS_PIXEL_SHADER || IS_VERTEX_SHADER
#error implicit macros
#endif
float4 gain;
float4 ps_main(float4 p : SV_POSITION) : SV_TARGET0 { return Tint() * gain; }
