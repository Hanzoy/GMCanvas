uniform sampler2D backdrop;
uniform vec4 capture;
uniform vec4 panel;
uniform vec2 pointer;
uniform float scale;
uniform float radius;
uniform float dark_mode;
uniform bool clear_glass;
uniform bool horizontal_pass;
uniform float lens_energy;
out vec4 output_color;

// p is relative to the panel center, in points. Positive distance is outside.
float rounded_distance(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

// The in-plane normal follows straight sides and turns around rounded corners.
vec2 edge_normal(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    vec2 outside = max(q, 0.0);
    vec2 normal = dot(outside, outside) > 0.0 ? normalize(outside)
        : (q.x > q.y ? vec2(1.0, 0.0) : vec2(0.0, 1.0));
    return normal * sign(p);
}

vec3 sample_backdrop(vec2 local) {
    vec2 center = clamp(local, vec2(0.5), capture.zw - 0.5);
    return texture(backdrop, center / vec2(textureSize(backdrop, 0))).rgb;
}

// Adjacent Gaussian taps share one bilinear fetch. Both passes work at framebuffer
// resolution, so resizing the window never changes the filter's sampling grid.
vec3 blur(vec2 center, vec2 axis, float sigma) {
    vec3 sum = sample_backdrop(center);
    float total = 1.0;
    float weight = 1.0;
    float ratio = exp(-0.5 / (sigma * sigma));
    float ratio_step = ratio * ratio;
    // Generate consecutive physical-pixel weights, including at noninteger DPI.
    // Widening the spacing between samples would leave a pattern in narrow strokes.
    for (float i = 1.0; i < 3.0 * sigma; i += 2.0) {
        float first = weight * ratio;
        ratio *= ratio_step;
        weight = first * ratio;
        ratio *= ratio_step;
        float pair = first + weight;
        vec2 offset = axis * (i + weight / pair);
        sum += (sample_backdrop(center - offset) + sample_backdrop(center + offset)) * pair;
        total += 2.0 * pair;
    }
    return sum / total;
}

void main() {
    vec2 pixel = gl_FragCoord.xy;
    vec2 half_size = panel.zw / (2.0 * scale);
    float short_side = min(half_size.x, half_size.y);
    float panel_weight = smoothstep(20.0, 68.0, short_side);
    float large_panel = smoothstep(110.0, 160.0, short_side);
    float sigma = clear_glass ? mix(1.15, 3.2, panel_weight) : mix(2.0, 4.55, panel_weight);
    sigma = (sigma + large_panel * (clear_glass ? 3.8 : 4.45)) * scale;
    if (horizontal_pass) {
        output_color = vec4(blur(pixel, vec2(1.0, 0.0), sigma), 1.0);
        return;
    }
    vec2 p = (pixel - panel.xy) / scale - half_size;
    float r = min(radius, min(half_size.x, half_size.y));
    float d = rounded_distance(p, half_size, r);
    float coverage = clamp(0.5 - d * scale, 0.0, 1.0);
    float inset = max(-d, 0.0);

    if (lens_energy > 0.0) {
        float shadow_offset = mix(0.8, 2.2, lens_energy);
        float shadow_blur = mix(4.0, 8.5, lens_energy);
        float sd = rounded_distance(p + vec2(0.0, shadow_offset), half_size, r);
        float shadow = (1.0 - smoothstep(-1.0, shadow_blur, sd))
            * mix(mix(0.06, 0.13, lens_energy), mix(0.16, 0.26, lens_energy), dark_mode);
        if (coverage == 0.0) {
            output_color = vec4(0.0, 0.0, 0.0, shadow);
            return;
        }

        vec2 normal = edge_normal(p, half_size, r);
        float bezel = min(r * 0.92, mix(6.0, 13.5, lens_energy));
        float shoulder = 1.0 - clamp(inset / max(bezel, 0.001), 0.0, 1.0);
        vec2 center = panel.xy + panel.zw * 0.5;
        vec2 normalized_p = p / max(half_size, vec2(1.0));
        float r2 = clamp(dot(normalized_p, normalized_p), 0.0, 1.4);
        float magnification = 1.0 + 0.14 * lens_energy * (1.0 - 0.22 * r2);
        vec2 refracted = center + (pixel - center) / magnification;

        // A shallow convex dome joins the steeper shoulder of the capsule.
        float u2 = shoulder * shoulder;
        float height = sqrt(sqrt(max(0.0001, 1.0 - u2 * u2)));
        float nz = height * height * height;
        vec2 dome_normal = normalized_p * vec2(0.22, 0.26) * nz;
        vec3 surface_normal = normalize(vec3(normal * u2 * shoulder + dome_normal, nz));
        vec3 ray = refract(vec3(0.0, 0.0, -1.0), surface_normal, 1.0 / 1.52);
        float thickness = bezel * 0.92 * (0.28 + 0.72 * height) * lens_energy;
        refracted += scale * thickness * ray.xy / max(-ray.z, 0.35);

        vec2 local = refracted - capture.xy;
        float dispersion = 0.65 * lens_energy * scale * pow(shoulder, 1.9);
        vec3 color = sample_backdrop(local);
        if (dispersion > 0.06) {
            color.r = sample_backdrop(local + normal * dispersion).r;
            color.b = sample_backdrop(local - normal * dispersion).b;
        }
        output_color = vec4(color * coverage, coverage + (1.0 - coverage) * shadow);
        return;
    }

    // Composite the contact shadow outside the lens so it never darkens the capture.
    float shadow_distance = rounded_distance(p + vec2(0.0, 2.0), half_size, r);
    float shadow = (1.0 - smoothstep(-2.0, 8.0, shadow_distance)) * mix(0.085, 0.23, dark_mode);
    if (coverage == 0.0) {
        output_color = vec4(0.0, 0.0, 0.0, shadow);
        return;
    }

    vec2 normal = edge_normal(p, half_size, r);
    float bezel = min(r, mix(9.0, 16.0, panel_weight));
    float shoulder = 1.0 - clamp(inset / bezel, 0.0, 1.0);
    vec2 refracted = pixel;
    if (shoulder > 0.0) {
        // The normal of the convex section u^4 + h^4 = 1 is proportional to (u^3, h^3).
        float u2 = shoulder * shoulder;
        float h = sqrt(sqrt(max(0.0, 1.0 - u2 * u2)));
        vec3 surface_normal = normalize(vec3(normal * u2 * shoulder, h * h * h));
        vec3 ray = refract(vec3(0.0, 0.0, -1.0), surface_normal, 1.0 / 1.5);
        // Enter and leave the curved edge at zero displacement. A moving stroke
        // stays connected to the part of the stroke outside the glass.
        float depth = bezel * 0.9 * smoothstep(0.0, 0.48, inset / bezel);
        refracted += scale * depth * ray.xy / -ray.z;
    }

    vec3 backdrop_color = blur(refracted - capture.xy, vec2(0.0, 1.0), sigma);
    vec3 material = mix(vec3(0.976, 0.980, 0.990), vec3(0.118, 0.125, 0.145), dark_mode);
    float tint = clear_glass ? mix(0.16, 0.30, panel_weight) + 0.05 * dark_mode
                             : mix(0.42, 0.69, panel_weight) + 0.08 * dark_mode;
    // Keep text on large surfaces readable as bright or dark objects pass beneath it.
    if (clear_glass) {
        tint = max(tint, mix(tint, 0.44 + 0.08 * dark_mode, large_panel));
    }
    float contrast = abs(dot(backdrop_color - material, vec3(0.2126, 0.7152, 0.0722)));
    tint = 1.0 - (1.0 - tint) / (1.0 + 4.0 * large_panel * contrast);
    vec3 color = mix(backdrop_color, material, tint);

    float facing = dot(normal, vec2(-0.60, 0.80));
    float key = max(facing, 0.0);
    float bounce = max(-facing, 0.0);
    float rim = 1.0 - smoothstep(0.25, 1.65, inset);
    float glint = rim * (0.04 + 0.24 * key * key + 0.08 * bounce * bounce);

    // A second, localized reflection follows the pointer around this lens.
    vec2 cursor = (pointer - panel.xy) / scale - half_size;
    vec2 direction = cursor / half_size;
    float reach = length(direction);
    float alignment = max(dot(normal, direction / max(reach, 0.001)), 0.0);
    float proximity = 1.0 - smoothstep(24.0, 132.0, length(p - cursor));
    float hover = 1.0 - smoothstep(0.0, 12.0, rounded_distance(cursor, half_size, r));
    glint += rim * 0.28 * hover * proximity * smoothstep(0.12, 0.90, reach)
        * alignment * alignment;

    color *= 1.0 - mix(0.018, 0.04, dark_mode) * shoulder;
    // Ease the material in from the original framebuffer at the silhouette.
    float body = coverage * smoothstep(-0.5, min(4.0, bezel), inset);
    float reflection = coverage * glint;
    float alpha = body + reflection * (1.0 - body);
    output_color = vec4(color * body * (1.0 - reflection) + reflection,
                        alpha + (1.0 - coverage) * shadow);
}
