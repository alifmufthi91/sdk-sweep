#include <metal_stdlib>
#include <simd/simd.h>

using namespace metal;

float4 hsla_to_rgba(Hsla hsla);
float3 srgb_to_linear(float3 color);
float3 linear_to_srgb(float3 color);
float4 srgb_to_oklab(float4 color);
float4 oklab_to_srgb(float4 color);
float4 to_device_position(float2 unit_vertex, Bounds_ScaledPixels bounds,
                          constant Size_DevicePixels *viewport_size);
float4 to_device_position_transformed(float2 unit_vertex, Bounds_ScaledPixels bounds,
                          TransformationMatrix transformation,
                          constant Size_DevicePixels *input_viewport_size);

float2 to_tile_position(float2 unit_vertex, AtlasTile tile,
                        constant Size_DevicePixels *atlas_size);
float4 distance_from_clip_rect(float2 unit_vertex, Bounds_ScaledPixels bounds,
                               Bounds_ScaledPixels clip_bounds);
float4 distance_from_clip_rect_transformed(float2 unit_vertex, Bounds_ScaledPixels bounds,
                               Bounds_ScaledPixels clip_bounds, TransformationMatrix transformation);
float corner_dash_velocity(float dv1, float dv2);
float dash_alpha(float t, float period, float length, float dash_velocity,
                 float antialias_threshold);
float quarter_ellipse_sdf(float2 point, float2 radii);
float pick_corner_radius(float2 center_to_point, Corners_ScaledPixels corner_radii);
float quad_sdf(float2 point, Bounds_ScaledPixels bounds,
               Corners_ScaledPixels corner_radii);
float quad_sdf_impl(float2 center_to_point, float corner_radius);
float gaussian(float x, float sigma);
float2 erf(float2 x);
float blur_along_x(float x, float y, float sigma, float corner,
                   float2 half_size);
float4 over(float4 below, float4 above);
float radians(float degrees);
float4 fill_color(Background background, float2 position, Bounds_ScaledPixels bounds,
  float4 solid_color, float4 color0, float4 color1);

struct GradientColor {
  float4 solid;
  float4 color0;
  float4 color1;
};
GradientColor prepare_fill_color(uint tag, uint color_space, Hsla solid, Hsla color0, Hsla color1);

// Added for Sweep.
float4 light_color(Quad quad, float2 position, float4 solid, float4 color0, float4 color1);

struct QuadVertexOutput {
  uint quad_id [[flat]];
  float4 position [[position]];
  float4 border_color [[flat]];
  float4 background_solid [[flat]];
  float4 background_color0 [[flat]];
  float4 background_color1 [[flat]];
  float clip_distance [[clip_distance]][4];
};

struct QuadFragmentInput {
  uint quad_id [[flat]];
  float4 position [[position]];
  float4 border_color [[flat]];
  float4 background_solid [[flat]];
  float4 background_color0 [[flat]];
  float4 background_color1 [[flat]];
};

vertex QuadVertexOutput quad_vertex(uint unit_vertex_id [[vertex_id]],
                                    uint quad_id [[instance_id]],
                                    constant float2 *unit_vertices
                                    [[buffer(QuadInputIndex_Vertices)]],
                                    constant Quad *quads
                                    [[buffer(QuadInputIndex_Quads)]],
                                    constant Size_DevicePixels *viewport_size
                                    [[buffer(QuadInputIndex_ViewportSize)]]) {
  float2 unit_vertex = unit_vertices[unit_vertex_id];
  Quad quad = quads[quad_id];
  // Leave room for the thin outside edge without moving the lens or its content mask.
  if ((quad.glass_members > 1 || (quad.glass_flags & 2) || quad.glass_spacing < 0.0) && !(quad.glass_flags & 4) && !quad.glass_increased_contrast) {
    float pad = ceil(quad.glass_scale * (quad.glass_group_edge.shadow ? 10.0 : 1.0));
    quad.bounds.origin.x -= pad;
    quad.bounds.origin.y -= pad;
    quad.bounds.size.width += 2.0 * pad;
    quad.bounds.size.height += 2.0 * pad;
  }
  float4 device_position =
      to_device_position(unit_vertex, quad.bounds, viewport_size);
  float4 clip_distance = distance_from_clip_rect(unit_vertex, quad.bounds,
                                                 quad.content_mask.bounds);
  float4 border_color = hsla_to_rgba(quad.border_color);

  GradientColor gradient = prepare_fill_color(
    quad.background.tag,
    quad.background.color_space,
    quad.background.solid,
    quad.background.colors[0].color,
    quad.background.colors[1].color
  );

  return QuadVertexOutput{
      quad_id,
      device_position,
      border_color,
      gradient.solid,
      gradient.color0,
      gradient.color1,
      {clip_distance.x, clip_distance.y, clip_distance.z, clip_distance.w}};
}

fragment float4 quad_fragment(QuadFragmentInput input [[stage_in]],
                              constant Quad *quads
                              [[buffer(QuadInputIndex_Quads)]]) {
  Quad quad = quads[input.quad_id];
  // Added for Sweep.
  if (uint(quad.background.tag) >= 3) {
    return light_color(quad, input.position.xy, input.background_solid,
      input.background_color0, input.background_color1);
  }
  float4 background_color = fill_color(quad.background, input.position.xy, quad.bounds,
    input.background_solid, input.background_color0, input.background_color1);

  bool unrounded = quad.corner_radii.top_left == 0.0 &&
    quad.corner_radii.bottom_left == 0.0 &&
    quad.corner_radii.top_right == 0.0 &&
    quad.corner_radii.bottom_right == 0.0;

  // Fast path when the quad is not rounded and doesn't have any border
  if (quad.border_widths.top == 0.0 &&
      quad.border_widths.left == 0.0 &&
      quad.border_widths.right == 0.0 &&
      quad.border_widths.bottom == 0.0 &&
      unrounded) {
    return background_color;
  }

  float2 size = float2(quad.bounds.size.width, quad.bounds.size.height);
  float2 half_size = size / 2.0;
  float2 point = input.position.xy - float2(quad.bounds.origin.x, quad.bounds.origin.y);
  float2 center_to_point = point - half_size;

  // Signed distance field threshold for inclusion of pixels. 0.5 is the
  // minimum distance between the center of the pixel and the edge.
  const float antialias_threshold = 0.5;

  // Radius of the nearest corner
  float corner_radius = pick_corner_radius(center_to_point, quad.corner_radii);

  // Width of the nearest borders
  float2 border = float2(
    center_to_point.x < 0.0 ? quad.border_widths.left : quad.border_widths.right,
    center_to_point.y < 0.0 ? quad.border_widths.top : quad.border_widths.bottom
  );

  // 0-width borders are reduced so that `inner_sdf >= antialias_threshold`.
  // The purpose of this is to not draw antialiasing pixels in this case.
  float2 reduced_border = float2(
    border.x == 0.0 ? -antialias_threshold : border.x,
    border.y == 0.0 ? -antialias_threshold : border.y);

  // Vector from the corner of the quad bounds to the point, after mirroring
  // the point into the bottom right quadrant. Both components are <= 0.
  float2 corner_to_point = fabs(center_to_point) - half_size;

  // Vector from the point to the center of the rounded corner's circle, also
  // mirrored into bottom right quadrant.
  float2 corner_center_to_point = corner_to_point + corner_radius;

  // Whether the nearest point on the border is rounded
  bool is_near_rounded_corner =
    corner_center_to_point.x >= 0.0 &&
    corner_center_to_point.y >= 0.0;

  // Vector from straight border inner corner to point.
  //
  // 0-width borders are turned into width -1 so that inner_sdf is > 1.0 near
  // the border. Without this, antialiasing pixels would be drawn.
  float2 straight_border_inner_corner_to_point = corner_to_point + reduced_border;

  // Whether the point is beyond the inner edge of the straight border
  bool is_beyond_inner_straight_border =
    straight_border_inner_corner_to_point.x > 0.0 ||
    straight_border_inner_corner_to_point.y > 0.0;


  // Whether the point is far enough inside the quad, such that the pixels are
  // not affected by the straight border.
  bool is_within_inner_straight_border =
    straight_border_inner_corner_to_point.x < -antialias_threshold &&
    straight_border_inner_corner_to_point.y < -antialias_threshold;

  // Fast path for points that must be part of the background
  if (is_within_inner_straight_border && !is_near_rounded_corner) {
    return background_color;
  }

  // Signed distance of the point to the outside edge of the quad's border
  float outer_sdf = quad_sdf_impl(corner_center_to_point, corner_radius);

  // Approximate signed distance of the point to the inside edge of the quad's
  // border. It is negative outside this edge (within the border), and
  // positive inside.
  //
  // This is not always an accurate signed distance:
  // * The rounded portions with varying border width use an approximation of
  //   nearest-point-on-ellipse.
  // * When it is quickly known to be outside the edge, -1.0 is used.
  float inner_sdf = 0.0;
  if (corner_center_to_point.x <= 0.0 || corner_center_to_point.y <= 0.0) {
    // Fast paths for straight borders
    inner_sdf = -max(straight_border_inner_corner_to_point.x,
                     straight_border_inner_corner_to_point.y);
  } else if (is_beyond_inner_straight_border) {
    // Fast path for points that must be outside the inner edge
    inner_sdf = -1.0;
  } else if (reduced_border.x == reduced_border.y) {
    // Fast path for circular inner edge.
    inner_sdf = -(outer_sdf + reduced_border.x);
  } else {
    float2 ellipse_radii = max(float2(0.0), float2(corner_radius) - reduced_border);
    inner_sdf = quarter_ellipse_sdf(corner_center_to_point, ellipse_radii);
  }

  // Negative when inside the border
  float border_sdf = max(inner_sdf, outer_sdf);

  float4 color = background_color;
  if (border_sdf < antialias_threshold) {
    float4 border_color = input.border_color;

    // Dashed border logic when border_style == 1
    if (quad.border_style == 1) {
      // Position along the perimeter in "dash space", where each dash
      // period has length 1
      float t = 0.0;

      // Total number of dash periods, so that the dash spacing can be
      // adjusted to evenly divide it
      float max_t = 0.0;

      // Border width is proportional to dash size. This is the behavior
      // used by browsers, but also avoids dashes from different segments
      // overlapping when dash size is smaller than the border width.
      //
      // Dash pattern: (2 * border width) dash, (1 * border width) gap
      const float dash_length_per_width = 2.0;
      const float dash_gap_per_width = 1.0;
      const float dash_period_per_width = dash_length_per_width + dash_gap_per_width;

      // Since the dash size is determined by border width, the density of
      // dashes varies. Multiplying a pixel distance by this returns a
      // position in dash space - it has units (dash period / pixels). So
      // a dash velocity of (1 / 10) is 1 dash every 10 pixels.
      float dash_velocity = 0.0;

      // Dividing this by the border width gives the dash velocity
      const float dv_numerator = 1.0 / dash_period_per_width;

      if (unrounded) {
        // When corners aren't rounded, the dashes are separately laid
        // out on each straight line, rather than around the whole
        // perimeter. This way each line starts and ends with a dash.
        bool is_horizontal = corner_center_to_point.x < corner_center_to_point.y;

        // Choosing the right border width for dashed borders.
        // TODO: A better solution exists taking a look at the whole file.
        // this does not fix single dashed borders at the corners
        float2 dashed_border = float2(
        fmax(quad.border_widths.bottom, quad.border_widths.top),
        fmax(quad.border_widths.right, quad.border_widths.left));

        float border_width = is_horizontal ? dashed_border.x : dashed_border.y;
        dash_velocity = dv_numerator / border_width;
        t = is_horizontal ? point.x : point.y;
        t *= dash_velocity;
        max_t = is_horizontal ? size.x : size.y;
        max_t *= dash_velocity;
      } else {
        // When corners are rounded, the dashes are laid out clockwise
        // around the whole perimeter.

        float r_tr = quad.corner_radii.top_right;
        float r_br = quad.corner_radii.bottom_right;
        float r_bl = quad.corner_radii.bottom_left;
        float r_tl = quad.corner_radii.top_left;

        float w_t = quad.border_widths.top;
        float w_r = quad.border_widths.right;
        float w_b = quad.border_widths.bottom;
        float w_l = quad.border_widths.left;

        // Straight side dash velocities
        float dv_t = w_t <= 0.0 ? 0.0 : dv_numerator / w_t;
        float dv_r = w_r <= 0.0 ? 0.0 : dv_numerator / w_r;
        float dv_b = w_b <= 0.0 ? 0.0 : dv_numerator / w_b;
        float dv_l = w_l <= 0.0 ? 0.0 : dv_numerator / w_l;

        // Straight side lengths in dash space
        float s_t = (size.x - r_tl - r_tr) * dv_t;
        float s_r = (size.y - r_tr - r_br) * dv_r;
        float s_b = (size.x - r_br - r_bl) * dv_b;
        float s_l = (size.y - r_bl - r_tl) * dv_l;

        float corner_dash_velocity_tr = corner_dash_velocity(dv_t, dv_r);
        float corner_dash_velocity_br = corner_dash_velocity(dv_b, dv_r);
        float corner_dash_velocity_bl = corner_dash_velocity(dv_b, dv_l);
        float corner_dash_velocity_tl = corner_dash_velocity(dv_t, dv_l);

        // Corner lengths in dash space
        float c_tr = r_tr * (M_PI_F / 2.0) * corner_dash_velocity_tr;
        float c_br = r_br * (M_PI_F / 2.0) * corner_dash_velocity_br;
        float c_bl = r_bl * (M_PI_F / 2.0) * corner_dash_velocity_bl;
        float c_tl = r_tl * (M_PI_F / 2.0) * corner_dash_velocity_tl;

        // Cumulative dash space upto each segment
        float upto_tr = s_t;
        float upto_r = upto_tr + c_tr;
        float upto_br = upto_r + s_r;
        float upto_b = upto_br + c_br;
        float upto_bl = upto_b + s_b;
        float upto_l = upto_bl + c_bl;
        float upto_tl = upto_l + s_l;
        max_t = upto_tl + c_tl;

        if (is_near_rounded_corner) {
          float radians = atan2(corner_center_to_point.y, corner_center_to_point.x);
          float corner_t = radians * corner_radius;

          if (center_to_point.x >= 0.0) {
            if (center_to_point.y < 0.0) {
              dash_velocity = corner_dash_velocity_tr;
              // Subtracted because radians is pi/2 to 0 when
              // going clockwise around the top right corner,
              // since the y axis has been flipped
              t = upto_r - corner_t * dash_velocity;
            } else {
              dash_velocity = corner_dash_velocity_br;
              // Added because radians is 0 to pi/2 when going
              // clockwise around the bottom-right corner
              t = upto_br + corner_t * dash_velocity;
            }
          } else {
            if (center_to_point.y >= 0.0) {
              dash_velocity = corner_dash_velocity_bl;
              // Subtracted because radians is pi/1 to 0 when
              // going clockwise around the bottom-left corner,
              // since the x axis has been flipped
              t = upto_l - corner_t * dash_velocity;
            } else {
              dash_velocity = corner_dash_velocity_tl;
              // Added because radians is 0 to pi/2 when going
              // clockwise around the top-left corner, since both
              // axis were flipped
              t = upto_tl + corner_t * dash_velocity;
            }
          }
        } else {
          // Straight borders
          bool is_horizontal = corner_center_to_point.x < corner_center_to_point.y;
          if (is_horizontal) {
            if (center_to_point.y < 0.0) {
              dash_velocity = dv_t;
              t = (point.x - r_tl) * dash_velocity;
            } else {
              dash_velocity = dv_b;
              t = upto_bl - (point.x - r_bl) * dash_velocity;
            }
          } else {
            if (center_to_point.x < 0.0) {
              dash_velocity = dv_l;
              t = upto_tl - (point.y - r_tl) * dash_velocity;
            } else {
              dash_velocity = dv_r;
              t = upto_r + (point.y - r_tr) * dash_velocity;
            }
          }
        }
      }

      float dash_length = dash_length_per_width / dash_period_per_width;
      float desired_dash_gap = dash_gap_per_width / dash_period_per_width;

      // Straight borders should start and end with a dash, so max_t is
      // reduced to cause this.
      max_t -= unrounded ? dash_length : 0.0;
      if (max_t >= 1.0) {
        // Adjust dash gap to evenly divide max_t
        float dash_count = floor(max_t);
        float dash_period = max_t / dash_count;
        border_color.a *= dash_alpha(t, dash_period, dash_length, dash_velocity,
                                     antialias_threshold);
      } else if (unrounded) {
        // When there isn't enough space for the full gap between the
        // two start / end dashes of a straight border, reduce gap to
        // make them fit.
        float dash_gap = max_t - dash_length;
        if (dash_gap > 0.0) {
          float dash_period = dash_length + dash_gap;
          border_color.a *= dash_alpha(t, dash_period, dash_length, dash_velocity,
                                       antialias_threshold);
        }
      }
    }

    // Blend the border on top of the background and then linearly interpolate
    // between the two as we slide inside the background.
    float4 blended_border = over(background_color, border_color);
    color = mix(background_color, blended_border,
                saturate(antialias_threshold - inner_sdf));
  }

  return color * float4(1.0, 1.0, 1.0, saturate(antialias_threshold - outer_sdf));
}

// Returns the dash velocity of a corner given the dash velocity of the two
// sides, by returning the slower velocity (larger dashes).
//
// Since 0 is used for dash velocity when the border width is 0 (instead of
// +inf), this returns the other dash velocity in that case.
//
// An alternative to this might be to appropriately interpolate the dash
// velocity around the corner, but that seems overcomplicated.
float corner_dash_velocity(float dv1, float dv2) {
  if (dv1 == 0.0) {
    return dv2;
  } else if (dv2 == 0.0) {
    return dv1;
  } else {
    return min(dv1, dv2);
  }
}

// Returns alpha used to render antialiased dashes.
// `t` is within the dash when `fmod(t, period) < length`.
float dash_alpha(
    float t, float period, float length, float dash_velocity,
    float antialias_threshold) {
  float half_period = period / 2.0;
  float half_length = length / 2.0;
  // Value in [-half_period, half_period]
  // The dash is in [-half_length, half_length]
  float centered = fmod(t + half_period - half_length, period) - half_period;
  // Signed distance for the dash, negative values are inside the dash
  float signed_distance = abs(centered) - half_length;
  // Antialiased alpha based on the signed distance
  return saturate(antialias_threshold - signed_distance / dash_velocity);
}

// This approximates distance to the nearest point to a quarter ellipse in a way
// that is sufficient for anti-aliasing when the ellipse is not very eccentric.
// The components of `point` are expected to be positive.
//
// Negative on the outside and positive on the inside.
float quarter_ellipse_sdf(float2 point, float2 radii) {
  // Scale the space to treat the ellipse like a unit circle
  float2 circle_vec = point / radii;
  float unit_circle_sdf = length(circle_vec) - 1.0;
  // Approximate up-scaling of the length by using the average of the radii.
  //
  // TODO: A better solution would be to use the gradient of the implicit
  // function for an ellipse to approximate a scaling factor.
  return unit_circle_sdf * (radii.x + radii.y) * -0.5;
}

struct ShadowVertexOutput {
  float4 position [[position]];
  float4 color [[flat]];
  uint shadow_id [[flat]];
  float clip_distance [[clip_distance]][4];
};

struct ShadowFragmentInput {
  float4 position [[position]];
  float4 color [[flat]];
  uint shadow_id [[flat]];
};

vertex ShadowVertexOutput shadow_vertex(
    uint unit_vertex_id [[vertex_id]], uint shadow_id [[instance_id]],
    constant float2 *unit_vertices [[buffer(ShadowInputIndex_Vertices)]],
    constant Shadow *shadows [[buffer(ShadowInputIndex_Shadows)]],
    constant Size_DevicePixels *viewport_size
    [[buffer(ShadowInputIndex_ViewportSize)]]) {
  float2 unit_vertex = unit_vertices[unit_vertex_id];
  Shadow shadow = shadows[shadow_id];

  float margin = 3. * shadow.blur_radius;
  // Set the bounds of the shadow and adjust its size based on the shadow's
  // spread radius to achieve the spreading effect
  Bounds_ScaledPixels bounds = shadow.bounds;
  bounds.origin.x -= margin;
  bounds.origin.y -= margin;
  bounds.size.width += 2. * margin;
  bounds.size.height += 2. * margin;

  float4 device_position =
      to_device_position(unit_vertex, bounds, viewport_size);
  float4 clip_distance =
      distance_from_clip_rect(unit_vertex, bounds, shadow.content_mask.bounds);
  float4 color = hsla_to_rgba(shadow.color);

  return ShadowVertexOutput{
      device_position,
      color,
      shadow_id,
      {clip_distance.x, clip_distance.y, clip_distance.z, clip_distance.w}};
}

fragment float4 shadow_fragment(ShadowFragmentInput input [[stage_in]],
                                constant Shadow *shadows
                                [[buffer(ShadowInputIndex_Shadows)]]) {
  Shadow shadow = shadows[input.shadow_id];

  float2 origin = float2(shadow.bounds.origin.x, shadow.bounds.origin.y);
  float2 size = float2(shadow.bounds.size.width, shadow.bounds.size.height);
  float2 half_size = size / 2.;
  float2 center = origin + half_size;
  float2 point = input.position.xy - center;
  float corner_radius;
  if (point.x < 0.) {
    if (point.y < 0.) {
      corner_radius = shadow.corner_radii.top_left;
    } else {
      corner_radius = shadow.corner_radii.bottom_left;
    }
  } else {
    if (point.y < 0.) {
      corner_radius = shadow.corner_radii.top_right;
    } else {
      corner_radius = shadow.corner_radii.bottom_right;
    }
  }

  float alpha;
  if (shadow.blur_radius == 0.) {
    float distance = quad_sdf(input.position.xy, shadow.bounds, shadow.corner_radii);
    alpha = saturate(0.5 - distance);
  } else {
    // The signal is only non-zero in a limited range, so don't waste samples
    float low = point.y - half_size.y;
    float high = point.y + half_size.y;
    float start = clamp(-3. * shadow.blur_radius, low, high);
    float end = clamp(3. * shadow.blur_radius, low, high);

    // Accumulate samples (we can get away with surprisingly few samples)
    float step = (end - start) / 4.;
    float y = start + step * 0.5;
    alpha = 0.;
    for (int i = 0; i < 4; i++) {
      alpha += blur_along_x(point.x, point.y - y, shadow.blur_radius,
                            corner_radius, half_size) *
               gaussian(y, shadow.blur_radius) * step;
      y += step;
    }
  }

  return input.color * float4(1., 1., 1., alpha);
}

struct UnderlineVertexOutput {
  float4 position [[position]];
  float4 color [[flat]];
  uint underline_id [[flat]];
  float clip_distance [[clip_distance]][4];
};

struct UnderlineFragmentInput {
  float4 position [[position]];
  float4 color [[flat]];
  uint underline_id [[flat]];
};

vertex UnderlineVertexOutput underline_vertex(
    uint unit_vertex_id [[vertex_id]], uint underline_id [[instance_id]],
    constant float2 *unit_vertices [[buffer(UnderlineInputIndex_Vertices)]],
    constant Underline *underlines [[buffer(UnderlineInputIndex_Underlines)]],
    constant Size_DevicePixels *viewport_size
    [[buffer(ShadowInputIndex_ViewportSize)]]) {
  float2 unit_vertex = unit_vertices[unit_vertex_id];
  Underline underline = underlines[underline_id];
  float4 device_position =
      to_device_position(unit_vertex, underline.bounds, viewport_size);
  float4 clip_distance = distance_from_clip_rect(unit_vertex, underline.bounds,
                                                 underline.content_mask.bounds);
  float4 color = hsla_to_rgba(underline.color);
  return UnderlineVertexOutput{
      device_position,
      color,
      underline_id,
      {clip_distance.x, clip_distance.y, clip_distance.z, clip_distance.w}};
}

fragment float4 underline_fragment(UnderlineFragmentInput input [[stage_in]],
                                   constant Underline *underlines
                                   [[buffer(UnderlineInputIndex_Underlines)]]) {
  const float WAVE_FREQUENCY = 2.0;
  const float WAVE_HEIGHT_RATIO = 0.8;

  Underline underline = underlines[input.underline_id];
  if (underline.wavy) {
    float half_thickness = underline.thickness * 0.5;
    float2 origin =
        float2(underline.bounds.origin.x, underline.bounds.origin.y);

    float2 st = ((input.position.xy - origin) / underline.bounds.size.height) -
                float2(0., 0.5);
    float frequency = (M_PI_F * WAVE_FREQUENCY * underline.thickness) / underline.bounds.size.height;
    float amplitude = (underline.thickness * WAVE_HEIGHT_RATIO) / underline.bounds.size.height;

    float sine = sin(st.x * frequency) * amplitude;
    float dSine = cos(st.x * frequency) * amplitude * frequency;
    float distance = (st.y - sine) / sqrt(1. + dSine * dSine);
    float distance_in_pixels = distance * underline.bounds.size.height;
    float distance_from_top_border = distance_in_pixels - half_thickness;
    float distance_from_bottom_border = distance_in_pixels + half_thickness;
    float alpha = saturate(
        0.5 - max(-distance_from_bottom_border, distance_from_top_border));
    return input.color * float4(1., 1., 1., alpha);
  } else {
    return input.color;
  }
}

struct MonochromeSpriteVertexOutput {
  float4 position [[position]];
  float2 tile_position;
  float4 color [[flat]];
  float4 clip_distance;
};

struct MonochromeSpriteFragmentInput {
  float4 position [[position]];
  float2 tile_position;
  float4 color [[flat]];
  float4 clip_distance;
};

vertex MonochromeSpriteVertexOutput monochrome_sprite_vertex(
    uint unit_vertex_id [[vertex_id]], uint sprite_id [[instance_id]],
    constant float2 *unit_vertices [[buffer(SpriteInputIndex_Vertices)]],
    constant MonochromeSprite *sprites [[buffer(SpriteInputIndex_Sprites)]],
    constant Size_DevicePixels *viewport_size
    [[buffer(SpriteInputIndex_ViewportSize)]],
    constant Size_DevicePixels *atlas_size
    [[buffer(SpriteInputIndex_AtlasTextureSize)]]) {
  float2 unit_vertex = unit_vertices[unit_vertex_id];
  MonochromeSprite sprite = sprites[sprite_id];
  float4 device_position =
      to_device_position_transformed(unit_vertex, sprite.bounds, sprite.transformation, viewport_size);
  float4 clip_distance = distance_from_clip_rect_transformed(unit_vertex, sprite.bounds,
                                                 sprite.content_mask.bounds, sprite.transformation);
  float2 tile_position = to_tile_position(unit_vertex, sprite.tile, atlas_size);
  float4 color = hsla_to_rgba(sprite.color);
  return MonochromeSpriteVertexOutput{
      device_position,
      tile_position,
      color,
      {clip_distance.x, clip_distance.y, clip_distance.z, clip_distance.w}};
}

fragment float4 monochrome_sprite_fragment(
    MonochromeSpriteFragmentInput input [[stage_in]],
    constant MonochromeSprite *sprites [[buffer(SpriteInputIndex_Sprites)]],
    texture2d<float> atlas_texture [[texture(SpriteInputIndex_AtlasTexture)]]) {
  if (any(input.clip_distance < float4(0.0))) {
    return float4(0.0);
  }

  constexpr sampler atlas_texture_sampler(mag_filter::linear,
                                          min_filter::linear);
  float4 sample =
      atlas_texture.sample(atlas_texture_sampler, input.tile_position);
  float4 color = input.color;
  color.a *= sample.a;
  return color;
}

struct PolychromeSpriteVertexOutput {
  float4 position [[position]];
  float2 tile_position;
  uint sprite_id [[flat]];
  float clip_distance [[clip_distance]][4];
};

struct PolychromeSpriteFragmentInput {
  float4 position [[position]];
  float2 tile_position;
  uint sprite_id [[flat]];
};

vertex PolychromeSpriteVertexOutput polychrome_sprite_vertex(
    uint unit_vertex_id [[vertex_id]], uint sprite_id [[instance_id]],
    constant float2 *unit_vertices [[buffer(SpriteInputIndex_Vertices)]],
    constant PolychromeSprite *sprites [[buffer(SpriteInputIndex_Sprites)]],
    constant Size_DevicePixels *viewport_size
    [[buffer(SpriteInputIndex_ViewportSize)]],
    constant Size_DevicePixels *atlas_size
    [[buffer(SpriteInputIndex_AtlasTextureSize)]]) {

  float2 unit_vertex = unit_vertices[unit_vertex_id];
  PolychromeSprite sprite = sprites[sprite_id];
  float4 device_position =
      to_device_position(unit_vertex, sprite.bounds, viewport_size);
  float4 clip_distance = distance_from_clip_rect(unit_vertex, sprite.bounds,
                                                 sprite.content_mask.bounds);
  float2 tile_position = to_tile_position(unit_vertex, sprite.tile, atlas_size);
  return PolychromeSpriteVertexOutput{
      device_position,
      tile_position,
      sprite_id,
      {clip_distance.x, clip_distance.y, clip_distance.z, clip_distance.w}};
}

fragment float4 polychrome_sprite_fragment(
    PolychromeSpriteFragmentInput input [[stage_in]],
    constant PolychromeSprite *sprites [[buffer(SpriteInputIndex_Sprites)]],
    texture2d<float> atlas_texture [[texture(SpriteInputIndex_AtlasTexture)]]) {
  PolychromeSprite sprite = sprites[input.sprite_id];
  constexpr sampler atlas_texture_sampler(mag_filter::linear,
                                          min_filter::linear);
  float4 sample =
      atlas_texture.sample(atlas_texture_sampler, input.tile_position);
  float distance =
      quad_sdf(input.position.xy, sprite.bounds, sprite.corner_radii);

  float4 color = sample;
  if (sprite.grayscale) {
    float grayscale = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    color.r = grayscale;
    color.g = grayscale;
    color.b = grayscale;
  }
  color.a *= sprite.opacity * saturate(0.5 - distance);
  return color;
}

struct PathRasterizationVertexOutput {
  float4 position [[position]];
  float2 st_position;
  uint vertex_id [[flat]];
  float clip_rect_distance [[clip_distance]][4];
};

struct PathRasterizationFragmentInput {
  float4 position [[position]];
  float2 st_position;
  uint vertex_id [[flat]];
};

vertex PathRasterizationVertexOutput path_rasterization_vertex(
  uint vertex_id [[vertex_id]],
  constant PathRasterizationVertex *vertices [[buffer(PathRasterizationInputIndex_Vertices)]],
  constant Size_DevicePixels *atlas_size [[buffer(PathRasterizationInputIndex_ViewportSize)]]
) {
  PathRasterizationVertex v = vertices[vertex_id];
  float2 vertex_position = float2(v.xy_position.x, v.xy_position.y);
  float4 position = float4(
    vertex_position * float2(2. / atlas_size->width, -2. / atlas_size->height) + float2(-1., 1.),
    0.,
    1.
  );
  return PathRasterizationVertexOutput{
      position,
      float2(v.st_position.x, v.st_position.y),
      vertex_id,
      {
        v.xy_position.x - v.bounds.origin.x,
        v.bounds.origin.x + v.bounds.size.width - v.xy_position.x,
        v.xy_position.y - v.bounds.origin.y,
        v.bounds.origin.y + v.bounds.size.height - v.xy_position.y
      }
  };
}

fragment float4 path_rasterization_fragment(
  PathRasterizationFragmentInput input [[stage_in]],
  constant PathRasterizationVertex *vertices [[buffer(PathRasterizationInputIndex_Vertices)]]
) {
  float2 dx = dfdx(input.st_position);
  float2 dy = dfdy(input.st_position);

  PathRasterizationVertex v = vertices[input.vertex_id];
  Background background = v.color;
  Bounds_ScaledPixels path_bounds = v.bounds;
  float alpha;
  if (length(float2(dx.x, dy.x)) < 0.001) {
    alpha = 1.0;
  } else {
    float2 gradient = float2(
      (2. * input.st_position.x) * dx.x - dx.y,
      (2. * input.st_position.x) * dy.x - dy.y
    );
    float f = (input.st_position.x * input.st_position.x) - input.st_position.y;
    float distance = f / length(gradient);
    alpha = saturate(0.5 - distance);
  }

  GradientColor gradient_color = prepare_fill_color(
    background.tag,
    background.color_space,
    background.solid,
    background.colors[0].color,
    background.colors[1].color
  );

  float4 color = fill_color(
    background,
    input.position.xy,
    path_bounds,
    gradient_color.solid,
    gradient_color.color0,
    gradient_color.color1
  );
  return float4(color.rgb * color.a * alpha, alpha * color.a);
}

struct PathSpriteVertexOutput {
  float4 position [[position]];
  float2 texture_coords;
};

vertex PathSpriteVertexOutput path_sprite_vertex(
  uint unit_vertex_id [[vertex_id]],
  uint sprite_id [[instance_id]],
  constant float2 *unit_vertices [[buffer(SpriteInputIndex_Vertices)]],
  constant PathSprite *sprites [[buffer(SpriteInputIndex_Sprites)]],
  constant Size_DevicePixels *viewport_size [[buffer(SpriteInputIndex_ViewportSize)]]
) {
  float2 unit_vertex = unit_vertices[unit_vertex_id];
  PathSprite sprite = sprites[sprite_id];
  // Don't apply content mask because it was already accounted for when
  // rasterizing the path.
  float4 device_position =
      to_device_position(unit_vertex, sprite.bounds, viewport_size);

  float2 screen_position = float2(sprite.bounds.origin.x, sprite.bounds.origin.y) + unit_vertex * float2(sprite.bounds.size.width, sprite.bounds.size.height);
  float2 texture_coords = screen_position / float2(viewport_size->width, viewport_size->height);

  return PathSpriteVertexOutput{
    device_position,
    texture_coords
  };
}

fragment float4 path_sprite_fragment(
  PathSpriteVertexOutput input [[stage_in]],
  texture2d<float> intermediate_texture [[texture(SpriteInputIndex_AtlasTexture)]]
) {
  constexpr sampler intermediate_texture_sampler(mag_filter::linear, min_filter::linear);
  return intermediate_texture.sample(intermediate_texture_sampler, input.texture_coords);
}

struct SurfaceVertexOutput {
  float4 position [[position]];
  float2 texture_position;
  float clip_distance [[clip_distance]][4];
};

struct SurfaceFragmentInput {
  float4 position [[position]];
  float2 texture_position;
};

vertex SurfaceVertexOutput surface_vertex(
    uint unit_vertex_id [[vertex_id]], uint surface_id [[instance_id]],
    constant float2 *unit_vertices [[buffer(SurfaceInputIndex_Vertices)]],
    constant SurfaceBounds *surfaces [[buffer(SurfaceInputIndex_Surfaces)]],
    constant Size_DevicePixels *viewport_size
    [[buffer(SurfaceInputIndex_ViewportSize)]],
    constant Size_DevicePixels *texture_size
    [[buffer(SurfaceInputIndex_TextureSize)]]) {
  float2 unit_vertex = unit_vertices[unit_vertex_id];
  SurfaceBounds surface = surfaces[surface_id];
  float4 device_position =
      to_device_position(unit_vertex, surface.bounds, viewport_size);
  float4 clip_distance = distance_from_clip_rect(unit_vertex, surface.bounds,
                                                 surface.content_mask.bounds);
  // We are going to copy the whole texture, so the texture position corresponds
  // to the current vertex of the unit triangle.
  float2 texture_position = unit_vertex;
  return SurfaceVertexOutput{
      device_position,
      texture_position,
      {clip_distance.x, clip_distance.y, clip_distance.z, clip_distance.w}};
}

fragment float4 surface_fragment(SurfaceFragmentInput input [[stage_in]],
                                 texture2d<float> y_texture
                                 [[texture(SurfaceInputIndex_YTexture)]],
                                 texture2d<float> cb_cr_texture
                                 [[texture(SurfaceInputIndex_CbCrTexture)]]) {
  constexpr sampler texture_sampler(mag_filter::linear, min_filter::linear);
  const float4x4 ycbcrToRGBTransform =
      float4x4(float4(+1.0000f, +1.0000f, +1.0000f, +0.0000f),
               float4(+0.0000f, -0.3441f, +1.7720f, +0.0000f),
               float4(+1.4020f, -0.7141f, +0.0000f, +0.0000f),
               float4(-0.7010f, +0.5291f, -0.8860f, +1.0000f));
  float4 ycbcr = float4(
      y_texture.sample(texture_sampler, input.texture_position).r,
      cb_cr_texture.sample(texture_sampler, input.texture_position).rg, 1.0);

  return ycbcrToRGBTransform * ycbcr;
}

float4 hsla_to_rgba(Hsla hsla) {
  float h = hsla.h * 6.0; // Now, it's an angle but scaled in [0, 6) range
  float s = hsla.s;
  float l = hsla.l;
  float a = hsla.a;

  float c = (1.0 - fabs(2.0 * l - 1.0)) * s;
  float x = c * (1.0 - fabs(fmod(h, 2.0) - 1.0));
  float m = l - c / 2.0;

  float r = 0.0;
  float g = 0.0;
  float b = 0.0;

  if (h >= 0.0 && h < 1.0) {
    r = c;
    g = x;
    b = 0.0;
  } else if (h >= 1.0 && h < 2.0) {
    r = x;
    g = c;
    b = 0.0;
  } else if (h >= 2.0 && h < 3.0) {
    r = 0.0;
    g = c;
    b = x;
  } else if (h >= 3.0 && h < 4.0) {
    r = 0.0;
    g = x;
    b = c;
  } else if (h >= 4.0 && h < 5.0) {
    r = x;
    g = 0.0;
    b = c;
  } else {
    r = c;
    g = 0.0;
    b = x;
  }

  float4 rgba;
  rgba.x = (r + m);
  rgba.y = (g + m);
  rgba.z = (b + m);
  rgba.w = a;
  return rgba;
}

float3 srgb_to_linear(float3 color) {
  return pow(color, float3(2.2));
}

float3 linear_to_srgb(float3 color) {
  return pow(color, float3(1.0 / 2.2));
}

// Converts a sRGB color to the Oklab color space.
// Reference: https://bottosson.github.io/posts/oklab/#converting-from-linear-srgb-to-oklab
float4 srgb_to_oklab(float4 color) {
  // Convert non-linear sRGB to linear sRGB
  color = float4(srgb_to_linear(color.rgb), color.a);

  float l = 0.4122214708 * color.r + 0.5363325363 * color.g + 0.0514459929 * color.b;
  float m = 0.2119034982 * color.r + 0.6806995451 * color.g + 0.1073969566 * color.b;
  float s = 0.0883024619 * color.r + 0.2817188376 * color.g + 0.6299787005 * color.b;

  float l_ = pow(l, 1.0/3.0);
  float m_ = pow(m, 1.0/3.0);
  float s_ = pow(s, 1.0/3.0);

  return float4(
   	0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
   	1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
   	0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
   	color.a
  );
}

// Converts an Oklab color to the sRGB color space.
float4 oklab_to_srgb(float4 color) {
  float l_ = color.r + 0.3963377774 * color.g + 0.2158037573 * color.b;
  float m_ = color.r - 0.1055613458 * color.g - 0.0638541728 * color.b;
  float s_ = color.r - 0.0894841775 * color.g - 1.2914855480 * color.b;

  float l = l_ * l_ * l_;
  float m = m_ * m_ * m_;
  float s = s_ * s_ * s_;

  float3 linear_rgb = float3(
   	4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
   	-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
   	-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s
  );

  // Convert linear sRGB to non-linear sRGB
  return float4(linear_to_srgb(linear_rgb), color.a);
}

float4 to_device_position(float2 unit_vertex, Bounds_ScaledPixels bounds,
                          constant Size_DevicePixels *input_viewport_size) {
  float2 position =
      unit_vertex * float2(bounds.size.width, bounds.size.height) +
      float2(bounds.origin.x, bounds.origin.y);
  float2 viewport_size = float2((float)input_viewport_size->width,
                                (float)input_viewport_size->height);
  float2 device_position =
      position / viewport_size * float2(2., -2.) + float2(-1., 1.);
  return float4(device_position, 0., 1.);
}

float4 to_device_position_transformed(float2 unit_vertex, Bounds_ScaledPixels bounds,
                          TransformationMatrix transformation,
                          constant Size_DevicePixels *input_viewport_size) {
  float2 position =
      unit_vertex * float2(bounds.size.width, bounds.size.height) +
      float2(bounds.origin.x, bounds.origin.y);

  // Apply the transformation matrix to the position via matrix multiplication.
  float2 transformed_position = float2(0, 0);
  transformed_position[0] = position[0] * transformation.rotation_scale[0][0] + position[1] * transformation.rotation_scale[0][1];
  transformed_position[1] = position[0] * transformation.rotation_scale[1][0] + position[1] * transformation.rotation_scale[1][1];

  // Add in the translation component of the transformation matrix.
  transformed_position[0] += transformation.translation[0];
  transformed_position[1] += transformation.translation[1];

  float2 viewport_size = float2((float)input_viewport_size->width,
                                (float)input_viewport_size->height);
  float2 device_position =
      transformed_position / viewport_size * float2(2., -2.) + float2(-1., 1.);
  return float4(device_position, 0., 1.);
}


float2 to_tile_position(float2 unit_vertex, AtlasTile tile,
                        constant Size_DevicePixels *atlas_size) {
  float2 tile_origin = float2(tile.bounds.origin.x, tile.bounds.origin.y);
  float2 tile_size = float2(tile.bounds.size.width, tile.bounds.size.height);
  return (tile_origin + unit_vertex * tile_size) /
         float2((float)atlas_size->width, (float)atlas_size->height);
}

// Selects corner radius based on quadrant.
float pick_corner_radius(float2 center_to_point, Corners_ScaledPixels corner_radii) {
  if (center_to_point.x < 0.) {
    if (center_to_point.y < 0.) {
      return corner_radii.top_left;
    } else {
      return corner_radii.bottom_left;
    }
  } else {
    if (center_to_point.y < 0.) {
      return corner_radii.top_right;
    } else {
      return corner_radii.bottom_right;
    }
  }
}

// Signed distance of the point to the quad's border - positive outside the
// border, and negative inside.
float quad_sdf(float2 point, Bounds_ScaledPixels bounds,
               Corners_ScaledPixels corner_radii) {
    float2 half_size = float2(bounds.size.width, bounds.size.height) / 2.0;
    float2 center = float2(bounds.origin.x, bounds.origin.y) + half_size;
    float2 center_to_point = point - center;
    float corner_radius = pick_corner_radius(center_to_point, corner_radii);
    float2 corner_to_point = fabs(center_to_point) - half_size;
    float2 corner_center_to_point = corner_to_point + corner_radius;
    return quad_sdf_impl(corner_center_to_point, corner_radius);
}

// Implementation of quad signed distance field
float quad_sdf_impl(float2 corner_center_to_point, float corner_radius) {
    if (corner_radius == 0.0) {
        // Fast path for unrounded corners
        return max(corner_center_to_point.x, corner_center_to_point.y);
    } else {
        // Signed distance of the point from a quad that is inset by corner_radius
        // It is negative inside this quad, and positive outside
        float signed_distance_to_inset_quad =
            // 0 inside the inset quad, and positive outside
            length(max(float2(0.0), corner_center_to_point)) +
            // 0 outside the inset quad, and negative inside
            min(0.0, max(corner_center_to_point.x, corner_center_to_point.y));

        return signed_distance_to_inset_quad - corner_radius;
    }
}

// A standard gaussian function, used for weighting samples
float gaussian(float x, float sigma) {
  return exp(-(x * x) / (2. * sigma * sigma)) / (sqrt(2. * M_PI_F) * sigma);
}

// This approximates the error function, needed for the gaussian integral
float2 erf(float2 x) {
  float2 s = sign(x);
  float2 a = abs(x);
  float2 r1 = 1. + (0.278393 + (0.230389 + (0.000972 + 0.078108 * a) * a) * a) * a;
  float2 r2 = r1 * r1;
  return s - s / (r2 * r2);
}

float blur_along_x(float x, float y, float sigma, float corner,
                   float2 half_size) {
  float delta = min(half_size.y - corner - abs(y), 0.);
  float curved =
      half_size.x - corner + sqrt(max(0., corner * corner - delta * delta));
  float2 integral =
      0.5 + 0.5 * erf((x + float2(-curved, curved)) * (sqrt(0.5) / sigma));
  return integral.y - integral.x;
}

float4 distance_from_clip_rect(float2 unit_vertex, Bounds_ScaledPixels bounds,
                               Bounds_ScaledPixels clip_bounds) {
  float2 position =
      unit_vertex * float2(bounds.size.width, bounds.size.height) +
      float2(bounds.origin.x, bounds.origin.y);
  return float4(position.x - clip_bounds.origin.x,
                clip_bounds.origin.x + clip_bounds.size.width - position.x,
                position.y - clip_bounds.origin.y,
                clip_bounds.origin.y + clip_bounds.size.height - position.y);
}

float4 distance_from_clip_rect_transformed(float2 unit_vertex, Bounds_ScaledPixels bounds,
                               Bounds_ScaledPixels clip_bounds, TransformationMatrix transformation) {
  float2 position =
      unit_vertex * float2(bounds.size.width, bounds.size.height) +
      float2(bounds.origin.x, bounds.origin.y);
  float2 transformed_position = float2(0, 0);
  transformed_position[0] = position[0] * transformation.rotation_scale[0][0] + position[1] * transformation.rotation_scale[0][1];
  transformed_position[1] = position[0] * transformation.rotation_scale[1][0] + position[1] * transformation.rotation_scale[1][1];
  transformed_position[0] += transformation.translation[0];
  transformed_position[1] += transformation.translation[1];

  return float4(transformed_position.x - clip_bounds.origin.x,
                clip_bounds.origin.x + clip_bounds.size.width - transformed_position.x,
                transformed_position.y - clip_bounds.origin.y,
                clip_bounds.origin.y + clip_bounds.size.height - transformed_position.y);
}

float4 over(float4 below, float4 above) {
  float4 result;
  float alpha = above.a + below.a * (1.0 - above.a);
  result.rgb =
      (above.rgb * above.a + below.rgb * below.a * (1.0 - above.a)) / alpha;
  result.a = alpha;
  return result;
}

GradientColor prepare_fill_color(uint tag, uint color_space, Hsla solid,
                                     Hsla color0, Hsla color1) {
  GradientColor out;
  if (tag == 0 || tag == 2) {
    out.solid = hsla_to_rgba(solid);
  } else if (tag >= 3) {
    // Added for Sweep, see light_color.
    out.solid = hsla_to_rgba(solid);
    out.color0 = hsla_to_rgba(color0);
    out.color1 = hsla_to_rgba(color1);
  } else if (tag == 1) {
    out.color0 = hsla_to_rgba(color0);
    out.color1 = hsla_to_rgba(color1);

    // Prepare color space in vertex for avoid conversion
    // in fragment shader for performance reasons
    if (color_space == 1) {
      // Oklab
      out.color0 = srgb_to_oklab(out.color0);
      out.color1 = srgb_to_oklab(out.color1);
    }
  }

  return out;
}

float2x2 rotate2d(float angle) {
    float s = sin(angle);
    float c = cos(angle);
    return float2x2(c, -s, s, c);
}

float4 fill_color(Background background,
                      float2 position,
                      Bounds_ScaledPixels bounds,
                      float4 solid_color, float4 color0, float4 color1) {
  float4 color;

  switch (background.tag) {
    case 0:
      color = solid_color;
      break;
    case 1: {
      // -90 degrees to match the CSS gradient angle.
      float gradient_angle = background.gradient_angle_or_pattern_height;
      float radians = (fmod(gradient_angle, 360.0) - 90.0) * (M_PI_F / 180.0);
      float2 direction = float2(cos(radians), sin(radians));

      // Expand the short side to be the same as the long side
      if (bounds.size.width > bounds.size.height) {
          direction.y *= bounds.size.height / bounds.size.width;
      } else {
          direction.x *=  bounds.size.width / bounds.size.height;
      }

      // Get the t value for the linear gradient with the color stop percentages.
      float2 half_size = float2(bounds.size.width, bounds.size.height) / 2.;
      float2 center = float2(bounds.origin.x, bounds.origin.y) + half_size;
      float2 center_to_point = position - center;
      float t = dot(center_to_point, direction) / length(direction);
      // Check the direction to determine whether to use x or y
      if (abs(direction.x) > abs(direction.y)) {
          t = (t + half_size.x) / bounds.size.width;
      } else {
          t = (t + half_size.y) / bounds.size.height;
      }

      // Adjust t based on the stop percentages
      t = (t - background.colors[0].percentage)
        / (background.colors[1].percentage
        - background.colors[0].percentage);
      t = clamp(t, 0.0, 1.0);

      switch (background.color_space) {
        case 0:
          color = mix(color0, color1, t);
          break;
        case 1: {
          float4 oklab_color = mix(color0, color1, t);
          color = oklab_to_srgb(oklab_color);
          break;
        }
      }
      break;
    }
    case 2: {
        float gradient_angle_or_pattern_height = background.gradient_angle_or_pattern_height;
        float pattern_width = (gradient_angle_or_pattern_height / 65535.0f) / 255.0f;
        float pattern_interval = fmod(gradient_angle_or_pattern_height, 65535.0f) / 255.0f;
        float pattern_height = pattern_width + pattern_interval;
        float stripe_angle = M_PI_F / 4.0;
        float pattern_period = pattern_height * sin(stripe_angle);
        float2x2 rotation = rotate2d(stripe_angle);
        float2 relative_position = position - float2(bounds.origin.x, bounds.origin.y);
        float2 rotated_point = rotation * relative_position;
        float pattern = fmod(rotated_point.x, pattern_period);
        float distance = min(pattern, pattern_period - pattern) - pattern_period * (pattern_width / pattern_height) /  2.0f;
        color = solid_color;
        color.a *= saturate(0.5 - distance);
        break;
    }
  }

  return color;
}

// Added for Sweep: light inside a rounded quad, `edge_light`, `bloom` and `inner_glow` in
// color.rs. The same as light_color in windows/shaders.hlsl.
float4 light_color(Quad quad, float2 position, float4 solid, float4 color0, float4 color1) {
  float sdf = quad_sdf(position, quad.bounds, quad.corner_radii);
  float inside = saturate(0.5 - sdf);
  float amount = quad.background.gradient_angle_or_pattern_height;
  if (uint(quad.background.tag) == 3) {
    // Where the shape no longer covers itself after moving it by the width of a line.
    float2 x = float2(amount, 0.0);
    float2 y = float2(0.0, amount);
    float top = saturate(0.5 + quad_sdf(position - y, quad.bounds, quad.corner_radii));
    float bottom = saturate(0.5 + quad_sdf(position + y, quad.bounds, quad.corner_radii));
    float left = saturate(0.5 + quad_sdf(position - x, quad.bounds, quad.corner_radii));
    float right = saturate(0.5 + quad_sdf(position + x, quad.bounds, quad.corner_radii));
    float4 color = solid;
    color.a = 1.0 - (1.0 - color0.a * top) * (1.0 - color1.a * bottom)
        * (1.0 - solid.a * left) * (1.0 - solid.a * right);
    color.a *= inside;
    return color;
  }
  if (uint(quad.background.tag) == 4) {
    float2 size = float2(quad.bounds.size.width, quad.bounds.size.height);
    float2 origin = float2(quad.bounds.origin.x, quad.bounds.origin.y);
    float2 radii = size * float2(quad.background.colors[0].percentage, quad.background.colors[1].percentage);
    float2 center = origin + size * float2(0.5, amount);
    float t = length((position - center) / max(radii, float2(0.001, 0.001)));
    solid.a *= saturate(1.0 - t) * inside;
    return solid;
  }
  // A blur of CSS size b has a standard deviation of b / 2.
  float depth = -sdf - quad.background.colors[0].percentage;
  float2 fade = 0.5 - 0.5 * erf(float2(depth, 0.0) * (sqrt(2.0) / max(amount, 0.001)));
  solid.a *= fade.x * inside;
  return solid;
}

// xy is the outward normal, z is signed distance from this member.
static float3 glass_member(float2 local, float2 halfSize, float radius) {
  float2 corner = abs(local) - halfSize + radius;
  float2 arc = max(corner, 0.0);
  float2 normal = dot(arc, arc) > 1e-6 ? normalize(arc)
      : (corner.x > corner.y ? float2(1, 0) : float2(0, 1));
  return float3(normal * sign(local), length(arc) + min(max(corner.x, corner.y), 0.0) - radius);
}

// SwiftUI's continuous corner has three cubic segments per quadrant.
// Fold around the diagonal so only a shoulder or the center arc is needed.
// Coordinates are in radii, measured from the circular corner's center.
static float3 continuous_member(float2 local, float2 half_size, float radius, float3 circular) {
  auto q = (abs(local) - half_size) / radius + 1.0;
  auto swap_axes = q.x > q.y;
  auto p = swap_axes ? q.yx : q;
  auto room = swap_axes ? half_size.y : half_size.x;
  auto extension = clamp(room / radius - 1.0, 0.0, 0.528665);
  if (p.x <= -extension || p.y < 0.30) { return circular; }

  auto join = float2(0.368506, 0.925089);
  auto middle = (p.x - join.x) * 0.925089 > (p.y - join.y) * 0.368506;
  auto a = middle ? join : float2(-extension, 1.0);
  auto b = middle ? float2(0.627176, 0.83094) : float2(0.04 - 0.24307 * extension, 1.0);
  auto c = middle ? float2(0.83094, 0.627176) : float2(0.18 - 0.09154 * extension, 1.0);
  auto d = middle ? join.yx : join;
  // Project onto the cubic, starting at the chord and refining twice.
  auto u = 3.0 * (b - a);
  auto v = 3.0 * (c - b) - u;
  auto w = d - a - u - v;
  auto chord = d - a;
  auto t0 = clamp(dot(p - a, chord) / dot(chord, chord), 0.0, 1.0);
  auto g0 = u + t0 * (2.0 * v + t0 * 3.0 * w);
  auto e0 = p - a - t0 * (u + t0 * (v + t0 * w));
  auto t1 = clamp(t0 + dot(e0, g0) / dot(g0, g0), 0.0, 1.0);
  auto g1 = u + t1 * (2.0 * v + t1 * 3.0 * w);
  auto e1 = p - a - t1 * (u + t1 * (v + t1 * w));
  auto t = clamp(t1 + dot(e1, g1) / dot(g1, g1), 0.0, 1.0);
  auto g = u + t * (2.0 * v + t * 3.0 * w);
  auto n = normalize(float2(-g.y, g.x));
  auto delta = p - a - t * (u + t * (v + t * w));
  auto normal = (swap_axes ? n.yx : n) * sign(local);
  return float3(normal, dot(delta, n) * radius);
}

// SwiftUI Dark Regular at increased contrast compresses the gray ramp
// independently of color detail. Focus changes the balance of the two samples.
static float3 dark_contrast_regular(float3 wide, float3 detail, float w, float d, bool inactive) {
    float curve = 0.040 * d + 0.358 + (0.339 - 0.145 * w) * w;
    if (inactive) {
        return saturate(curve - 0.025 + 1.141 * (wide - w) + 0.083 * (detail - d));
    }
    return saturate(curve + 1.009 * (wide - w) + 0.236 * (detail - d));
}

// In-window material probe. The texture is the GPUI scene up to this quad.
float3 glass_saturation(float3 color, float amount) {
  if (amount == 1.0) return color;
  float gray = dot(color, float3(0.2126, 0.7152, 0.0722));
  return mix(float3(gray), color, amount);
}

fragment float4 glass_fragment(QuadFragmentInput input [[stage_in]],
                               constant Quad *quads [[buffer(QuadInputIndex_Quads)]],
                               constant float2 &origin [[buffer(0)]],
                               texture2d<float> backdrop [[texture(0)]]) {
  constexpr sampler linear(coord::normalized, address::clamp_to_edge, filter::linear, mip_filter::linear);
  Quad q = quads[input.quad_id];
  float2 halfSize = float2(q.bounds.size.width, q.bounds.size.height) * 0.5;
  float2 local = input.position.xy - float2(q.bounds.origin.x, q.bounds.origin.y) - halfSize;
  // Geometry stays in window pixels. Translate all texture lookups together.
  float2 pixel = input.position.xy - origin;
  float radius = min(q.corner_radii.top_left, min(halfSize.x, halfSize.y));
  if ((q.glass_flags & 1) != 0) {
    local = local.yx;
    halfSize = halfSize.yx;
  }
  // Uniform groups carry a half-span. Explicit circles carry the middle shift instead.
  bool trio = q.glass_diameters[0] > 0.0;
  float offset = trio ? 0.0 : q.glass_center_offset;
  float2 memberHalf = halfSize - float2(offset, 0);
  // Only the two adjacent members can contribute at a given x in a uniform row.
  float2 relative = local + float2(offset, 0);
  float pitch = 2.0 * offset / max(float(q.glass_members) - 1.0, 1.0);
  if (q.glass_members > 2 && pitch > 0.0) {
    float index = clamp(floor(relative.x / pitch), 0.0, float(q.glass_members) - 2.0);
    relative.x -= index * pitch;
  }
  float otherRadius = radius;
  float2 otherHalf = memberHalf;
  if (trio) {
    // The outer circles touch opposite ends. Only the middle moves with the gap difference.
    float first = q.glass_diameters[0] * 0.5;
    float middle = q.glass_diameters[1] * 0.5;
    float last = q.glass_diameters[2] * 0.5;
    float center = first - last + q.glass_center_offset;
    bool left = local.x < center;
    radius = left ? first : middle;
    otherRadius = left ? middle : last;
    memberHalf = float2(radius);
    otherHalf = float2(otherRadius);
    float start = left ? first - halfSize.x : center;
    relative.x = local.x - start;
    pitch = (left ? center : halfSize.x - last) - start;
  }
  float3 member = glass_member(relative, memberHalf, radius);
  // A single lens has no join. Negative spacing requests continuous corners.
  bool continuous = q.glass_members == 1 && q.glass_spacing < 0.0 && radius > 0.0;
  if (continuous) {
    member = continuous_member(relative, memberHalf, radius, member);
  }
  float distance = member.z;
  float2 normal = (q.glass_flags & 1) != 0 ? member.yx : member.xy;
  if (q.glass_center_offset > 0.0 || trio) {
    float3 other = glass_member(relative - float2(pitch, 0), otherHalf, otherRadius);
    // Keep lens depth continuous across the join, with lighting in screen coordinates.
    radius = mix(radius, otherRadius, smoothstep(-q.glass_scale, q.glass_scale, member.z - other.z));
    // Scale the smooth minimum's support as well as its depth. This cancels the
    // slope discontinuity where the two distances tie, even on oblique edges.
    float facing = saturate(0.5 - 0.5 * dot(member.xy, other.xy));
    float span = q.glass_spacing * facing;
    float h = saturate(1.0 - abs(member.z - other.z) / max(span, 1e-5));
    distance = min(member.z, other.z) - 0.25 * span * h * h;
    float2 gradient = float2(dfdx(distance), dfdy(distance));
    normal = dot(gradient, gradient) > 1e-6 ? normalize(gradient) : float2(0, 1);
    // Restore a pixel-wide antialiased contour near the saddle between members.
    distance /= clamp(length(gradient), 0.15, 1.0);
  }
  float coverage = saturate(0.5 - distance);
  float saturation = q.glass_increased_contrast ? 1.0 : q.glass_finish.saturation;
  bool group = q.glass_members > 1 && !(q.glass_flags & 4) && !q.glass_increased_contrast;
  float groupWeight = group ? saturate(1.0 - abs(2.0 * q.glass_strength - 1.0)) : 0.0;
  bool button = (q.glass_flags & 2) && !(q.glass_flags & 4) && !q.glass_increased_contrast;
  // Continuous Regular glass keeps the backdrop hue in the narrow crest.
  float rimWeight = button ? 1.0 : groupWeight;
  if (continuous && !(q.glass_flags & 4) && !q.glass_increased_contrast) {
    rimWeight = saturate(1.0 - abs(2.0 * q.glass_strength - 1.0));
  }
  // The outside keyline is strongest on vertical sides. Only the uncovered fraction shows.
  float shadow = 0.0;
  if (rimWeight > 0.0 && coverage < 1.0) {
    float edge = mix(0.49, q.glass_dark ? 0.015 : 0.14, abs(normal.y));
    float width = saturate(0.5 + 0.55 * q.glass_scale - distance);
    shadow = rimWeight * edge * width;
    if (button) {
      float2 uv = pixel / float2(backdrop.get_width(), backdrop.get_height());
      float3 outside = backdrop.sample(linear, uv, level(0.0)).rgb;
      constexpr float3 weights(0.2126, 0.7152, 0.0722);
      float raw = dot(outside, weights);
      if (!q.glass_dark) {
        shadow *= 1.0 - 0.44 * smoothstep(0.55, 0.88, raw) * (1.0 - abs(normal.y));
      }
      if (abs(normal.y) < 0.75) {
        // Resolve the one-point neutral keyline against the sharp backdrop.
        float3 filtered = backdrop.sample(linear, uv, level(log2(max(1.0, q.glass_scale)))).rgb;
        float value = dot(filtered, weights);
        float transmission = min(0.30 + 0.46 * value, q.glass_dark ? 0.66 - 0.19 * value : 1.0);
        float shade = 1.0 - saturate(value * transmission / max(raw, 0.001));
        float chroma = max(filtered.r, max(filtered.g, filtered.b)) - min(filtered.r, min(filtered.g, filtered.b));
        float falloff = saturate(1.0 + (0.5 - distance) / (0.53 * q.glass_scale));
        float side = (1.0 - smoothstep(0.30, 0.75, abs(normal.y))) * (1.0 - smoothstep(0.02, 0.09, chroma));
        float amount = smoothstep(0.0, 0.35, min(q.glass_strength, 1.0 - q.glass_strength));
        shadow = mix(shadow, shade * falloff * (1.0 - 0.80 * abs(normal.y)), amount * side);
      }
    }
    if (groupWeight > 0.0 && q.glass_group_edge.shadow > 0 && distance > 0.0) {
      // Screen-space normal keeps the cast below a vertical group too.
      float d = distance / q.glass_scale;
      float lower = smoothstep(0.1, 0.8, normal.y);
      float fade = 1.0 - smoothstep(-2.0, 5.0, d - 5.0 * normal.y);
      float amount = float(q.glass_group_edge.shadow) / 255.0;
      float dropShadow = 0.0125 * amount * groupWeight * lower * fade * smoothstep(0.0, 1.0, d);
      shadow += (1.0 - shadow) * dropShadow;
    }
  }
  if (coverage == 0.0) {
    if (shadow == 0.0) discard_fragment();
    return float4(0.0, 0.0, 0.0, shadow * q.background.solid.a);
  }
  // Standard materials use the same half-step 1:3:3:1 filter as glass.wgsl.
  if (q.glass_members == 0) {
    float2 extent = float2(backdrop.get_width(), backdrop.get_height());
    float lod = log2(max(q.glass_frost, 1.0));
    float3 blurred = 0.0;
    for (int y = -3; y <= 3; y += 2) {
      for (int x = -3; x <= 3; x += 2) {
        float weight = (abs(x) == 1 ? 3.0 : 1.0) * (abs(y) == 1 ? 3.0 : 1.0);
        float2 uv = (pixel + float2(x, y) * (0.25 * q.glass_frost)) / extent;
        blurred += backdrop.sample(linear, uv, level(lod)).rgb * (weight / 64.0);
      }
    }
    float3 face = mix(glass_saturation(blurred, saturation), float3(q.glass_brightness), q.glass_strength);
    return float4(saturate(face), coverage * q.background.solid.a);
  }
  // Fitted to the displacement of a diagonal transect across the native capsule.
  float depth = saturate(-distance / max(0.55 * radius, q.glass_scale));
  float reach = 1.0 - sqrt(depth * (2.0 - depth));
  if (groupWeight > 0.0) {
    // A shared Regular toolbar bends near the edge on the scale of its smallest circle.
    float r = trio ? 0.5 * min(q.glass_diameters[0], min(q.glass_diameters[1], q.glass_diameters[2])) : radius;
    float t = saturate(-distance / max(0.48 * r, q.glass_scale));
    float bend = min(1.0, 1.07 * r / (45.0 * q.glass_scale));
    if (q.glass_group_edge.falloff > 0 && q.glass_bend > 0.0) {
      // Mixed circles share a little of the largest radius at the very edge.
      float largest = 0.5 * max(q.glass_diameters[0], max(q.glass_diameters[1], q.glass_diameters[2]));
      float spread = clamp(largest / max(r, q.glass_scale) - 1.0, 0.0, 0.8);
      float tip = spread * (1.0 - smoothstep(0.0, 0.08, t));
      float shoulder = smoothstep(0.07, 0.16, t) * (1.0 - smoothstep(0.18, 0.48, t));
      float amount = float(q.glass_group_edge.falloff) / 255.0;
      bend = min(1.0, bend * (1.0 + amount * (0.20 * tip - 0.04 * shoulder)));
    }
    reach = mix(reach, bend * (1.0 - sqrt(t * (2.0 - t))), groupWeight);
  }
  // The bend of a standalone button tracks its height, including the square-ended sizes.
  if (button) {
    float r = min(halfSize.x, halfSize.y);
    float t = saturate(-distance / max(0.49 * r, q.glass_scale));
    reach = min(1.0, r / (45.0 * q.glass_scale)) * (1.0 - sqrt(t * (2.0 - t)));
  }
  bool capsule = q.glass_members == 1 && !button && q.glass_bend > 0.0
      && radius == min(memberHalf.x, memberHalf.y) && !(q.glass_flags & 4) && !q.glass_increased_contrast;
  float capsuleWeight = capsule ? saturate(1.0 - abs(2.0 * q.glass_strength - 1.0)) : 0.0;
  if (capsule && continuous && q.glass_strength < 0.5 && q.glass_bend > 1.25 * radius) {
    // Clear has a shorter edge ray and a broader transition into the flat face.
    float limit = 1.25 * radius / q.glass_bend;
    float t = saturate(-distance * sqrt(limit) / max(0.55 * radius, q.glass_scale));
    float clearReach = limit * (1.0 - sqrt(t * (2.0 - t)));
    reach = mix(clearReach, reach * radius / q.glass_bend, 2.0 * q.glass_strength);
  } else if (capsuleWeight > 0.0) {
    // At Regular strength a small capsule samples at most one cap radius away.
    reach *= mix(1.0, min(1.0, radius / q.glass_bend), capsuleWeight);
  }
  // Negative bend specifies outward displacement at the edge of a minifying lens.
  bool minify = q.glass_bend < 0.0;
  float2 ray = minify ? local / max(halfSize, float2(1.0)) : normal * reach;
  if (minify && (q.glass_flags & 1) != 0) ray = ray.yx;
  float2 sampleAt = pixel - ray * q.glass_bend;

  // Integrate an area at each tap to suppress aliasing on fine contour lines.
  float2 textureSize = float2(backdrop.get_width(), backdrop.get_height());
  // Keep the sharper response of small controls at the default glass strength.
  float frost = q.glass_frost;
  if (button) {
    float amount = 1.0 - 0.91 * (1.0 - saturate(2.0 * q.glass_strength - 1.0));
    frost = max(0.45 * q.glass_scale, frost * amount);
    if (!q.glass_dark) frost = max(frost, 0.75 * q.glass_scale * saturate(q.glass_strength / 0.35));
  }
  float lod = log2(max(frost, 1.0));
  float spread = frost * (1.0 + 0.5 * groupWeight);
  float3 color = 0.0;
  float energy = 0.0;
  float3 chromaLuma = 0.0;
  for (int y = -1; y <= 1; y++) {
    for (int x = -1; x <= 1; x++) {
      float w = (x == 0 ? 2.0 : 1.0) * (y == 0 ? 2.0 : 1.0) / 16.0;
      float2 uv = (sampleAt + float2(x, y) * spread) / textureSize;
      float3 tap = backdrop.sample(linear, uv, level(lod)).rgb;
      color += w * tap;
      if (group) {
        float3 chroma = tap - dot(tap, float3(1.0 / 3.0));
        energy += w * dot(chroma, chroma);
        chromaLuma += w * chroma * dot(tap, float3(0.2126, 0.7152, 0.0722));
      }
    }
  }
  if ((q.glass_flags & 4) != 0) {
    constexpr float3 luma(0.2126, 0.7152, 0.0722);
    float3 detail = backdrop.sample(linear, sampleAt / textureSize, level(log2(max(4.0 * q.glass_scale, 1.0)))).rgb;
    float w = dot(color, luma), d = dot(detail, luma);
    float3 clear, regular, frosted;
    if (q.glass_dark != 0) {
      clear = 0.935 * color - 0.259 * w + 0.110;
      if (q.glass_increased_contrast != 0) {
          regular = dark_contrast_regular(color, detail, w, d, true);
      } else {
          regular = 0.074 * detail + 1.013 * color + 0.026 * d - (0.125 + 0.421 * w) * w + 0.090;
      }
      frosted = 0.078 * detail + 0.712 * color - 0.018 * d - (0.358 + 0.160 * w) * w + 0.146;
    } else {
      clear = 0.888 * color - 0.246 * w + 0.292;
      regular = 0.357 * detail + 0.781 * color - 0.222 * d - (0.358 + 0.046 * w) * w + 0.405;
      frosted = 0.161 * detail + 0.557 * color - 0.087 * d - (0.388 + 0.022 * w) * w + 0.678;
    }
    color = mix(mix(saturate(clear), saturate(regular), saturate(2.0 * q.glass_strength)),
                saturate(frosted), saturate(2.0 * q.glass_strength - 1.0));
    if (q.glass_increased_contrast != 0) {
      // Inactive Clear keeps the standard diffuse native response.
      float2 regularFit = q.glass_dark ? float2(0.3263, -1.38/255.0) : float2(0.3527, 156.43/255.0);
      float2 frostedFit = q.glass_dark ? float2(0.1520, 20.33/255.0) : float2(0.1696, 198.99/255.0);
      float2 fit = mix(mix(float2(1, 0), regularFit, saturate(2.0 * q.glass_strength)),
                       frostedFit, saturate(2.0 * q.glass_strength - 1.0));
      color = saturate(color * fit.x + fit.y);
    }
    return float4(saturate(glass_saturation(color, saturation) + q.glass_brightness), coverage * q.background.solid.a);
  }
  // Both long horizontal edges catch a bright line on the native capsule.
  // Only the reflected light changes width. Keep the contour and refraction fixed.
  float rimScale = q.glass_scale * (q.glass_increased_contrast ? 1.0 : q.glass_finish.rim_width);
  float highlight = q.glass_increased_contrast ? 1.0 : q.glass_finish.highlight;
  float haloGain = q.glass_increased_contrast ? 1.0 : q.glass_finish.halo;
  float line = saturate(2.8 * (1.12 + distance / rimScale));
  float glow = 0.66 * exp(min(distance, 0.0) / (2.0 * rimScale));
  float facing = pow(abs(normal.y), 2.4);
  float regularMix = saturate(2.0 * q.glass_strength);
  float frostedMix = saturate(2.0 * q.glass_strength - 1.0);
  float strength = mix(1.0, 0.58 - 0.06 * normal.y, regularMix);
  constexpr float3 luma(0.2126, 0.7152, 0.0722);
  float3 clear = saturate(1.04 * color - 0.15 * dot(color, luma) + 0.16);
  bool clearRim = !button && !group && !minify && !q.glass_increased_contrast && regularMix < 1.0;
  if (clearRim) {
    // The SwiftUI gray ramp retains more contrast than the colored chart.
    float chroma = max(color.r, max(color.g, color.b)) - min(color.r, min(color.g, color.b));
    clear = mix(clear, saturate(0.955 * color + 0.126), 1.0 - smoothstep(0.025, 0.18, chroma));
  }
  if (minify) {
    clear = q.glass_dark ? 0.90 * color + 0.092 : 0.90 * color;
    strength *= 0.20;
  }
  if (regularMix > 0.0) {
    // Broaden fine strokes over light and dark paper without softening colored boundaries.
    float range = max(color.r, max(color.g, color.b)) - min(color.r, min(color.g, color.b));
    float tone = dot(color, luma);
    float neutral = (1.0 - smoothstep(0.04, 0.16, range)) * smoothstep(0.10, 0.22, abs(tone - 0.5));
    float detailLod = 0.5 + groupWeight * neutral * (log2(max(q.glass_scale, 1.0)) - 0.25);
    // Keep sub-point detail on the rim and filter the face over one point.
    float groupFace = groupWeight * smoothstep(2.0, 3.0, -distance / q.glass_scale);
    float pointLod = log2(max(q.glass_scale, 1.0));
    detailLod = mix(detailLod, max(detailLod, pointLod), groupFace);
    float diffusion = float(q.glass_group_edge.diffusion) / 255.0;
    if (groupWeight > 0.0 && q.glass_bend > 0.0 && (q.glass_group_edge.filtering > 0 || diffusion > 0.0)) {
      // Broaden the footprint near the edge. Keep the explicit filter endpoint.
      float edge = groupWeight * (1.0 - smoothstep(0.3, 2.0, -distance / q.glass_scale));
      float rayAmount = saturate(q.glass_bend / max(radius, q.glass_scale));
      detailLod = mix(detailLod, max(detailLod, pointLod + 0.6), edge * rayAmount * diffusion);
      detailLod = mix(detailLod, 1.25 + pointLod, edge * float(q.glass_group_edge.filtering) / 255.0);
    }
    if (button && !q.glass_dark) detailLod = log2(max(q.glass_scale, 1.0));
    float3 detail = backdrop.sample(linear, sampleAt / textureSize, level(detailLod)).rgb;
    float3 regular, frosted;
    if (q.glass_dark != 0) {
        float wide_luma = dot(color, luma);
        float detail_luma = dot(detail, luma);
        if (q.glass_increased_contrast != 0 && !minify) {
            regular = dark_contrast_regular(color, detail, wide_luma, detail_luma, false);
        } else {
            regular = saturate(0.217 * detail + 0.882 * color - 0.083 * detail_luma
                               + 0.124 - (0.047 + 0.417 * wide_luma) * wide_luma);
        }
        frosted = saturate(0.054 * detail + 0.745 * color - 0.006 * detail_luma
                           + 0.161 - (0.379 + 0.165 * wide_luma) * wide_luma);
        strength = mix(1.0, mix(0.249 - 0.034 * normal.y, 0.206 - 0.011 * normal.y, frostedMix), regularMix);
    } else {
        regular = saturate(0.41 * detail + 0.62 * color
                                  - 0.14 * dot(detail, luma) - 0.29 * dot(color, luma) + 0.421);
        frosted = saturate(0.177 * detail + 0.514 * color
                                  - 0.089 * dot(detail, luma) - 0.353 * dot(color, luma) + 0.704);
    }
    if (button) {
      // Small glass faces compress the tonal extremes of quiet backdrops.
      float quiet = 1.0 - smoothstep(0.09, 0.22, range);
      float shift = q.glass_dark ? 0.08 * max(tone - 0.5, 0.0) : 0.15 * (0.52 - tone);
      // Leave the pale outer reflection intact as the bright face darkens.
      if (shift < 0.0) shift *= smoothstep(0.8, 2.0, -distance / q.glass_scale);
      regular = saturate(regular + quiet * shift);
      if (!q.glass_dark) {
        float vivid = smoothstep(0.43, 0.64, range) * (1.0 - smoothstep(0.42, 0.76, tone));
        float dim = smoothstep(0.08, 0.22, range) * (1.0 - smoothstep(0.18, 0.43, tone));
        regular = saturate(regular + max(vivid, dim) * (0.090 + 0.27 * (color - tone)));
        // Estimate local color from a broader neighborhood. A per-pixel
        // contrast gate shimmers as fine detail crosses the sampling grid.
        float levelWidth = log2(max(4.0 * q.glass_scale, 1.0));
        float2 span = float2(4.0, 3.0) * q.glass_scale;
        float3 low = backdrop.sample(linear, (sampleAt - span) / textureSize, level(levelWidth)).rgb;
        float3 high = backdrop.sample(linear, (sampleAt + span) / textureSize, level(levelWidth)).rgb;
        float3 field = 0.5 * (low + high);
        float value = dot(field, luma);
        float chroma = max(field.r, max(field.g, field.b)) - min(field.r, min(field.g, field.b));
        float shadow = (1.0 - smoothstep(0.09, 0.22, value)) * smoothstep(0.045, 0.11, chroma)
                     * (1.0 - smoothstep(0.15, 0.26, chroma));
        float textured = smoothstep(0.00001, 0.00055, dot(high - low, high - low));
        float mid = smoothstep(0.21, 0.34, value) * (1.0 - smoothstep(0.61, 0.78, value));
        float interior = smoothstep(0.8, 2.4, -distance / q.glass_scale);
        regular = saturate(regular + interior * (shadow * (0.062 + 1.25 * (field - value))
                           + (0.043 + 0.085 * (field - value)) * mid * textured));
      }
      // Broad neutral edges change the apparent brightness of the entire
      // button. Sample across its face so moving detail can't toggle the fit.
      float2 center = pixel - local;
      float2 arm = float2(0.70 * halfSize.x, 0.0);
      float broad = log2(max(1.0, min(8.0 * q.glass_scale, 0.60 * halfSize.y)));
      float3 a = backdrop.sample(linear, (center - arm) / textureSize, level(broad)).rgb;
      float3 b = backdrop.sample(linear, center / textureSize, level(broad)).rgb;
      float3 c = backdrop.sample(linear, (center + arm) / textureSize, level(broad)).rgb;
      float3 levels = float3(dot(a, luma), dot(b, luma), dot(c, luma));
      float contrast = max(levels.x, max(levels.y, levels.z)) - min(levels.x, min(levels.y, levels.z));
      float3 field = (a + b + c) / 3.0;
      float chroma = max(field.r, max(field.g, field.b)) - min(field.r, min(field.g, field.b));
      float weight = smoothstep(0.18, 0.48, contrast) * (1.0 - smoothstep(0.06, 0.17, chroma));
      // Opposing hues can average to gray. Keep a saturated part of the
      // backdrop from being mistaken for a neutral edge.
      float3 spreadRGB = max(abs(a - a.yzx), max(abs(b - b.yzx), abs(c - c.yzx)));
      weight *= 1.0 - smoothstep(0.12, 0.20, max(spreadRGB.x, max(spreadRGB.y, spreadRGB.z)));
      float inside = smoothstep(1.0, 2.6, -distance / q.glass_scale);
      float bias = q.glass_dark ? -0.042 * tone : 0.058 - 0.024 * tone;
      // With very little chroma, dark detail needs more separation in
      // light glass, while bright grays roll off earlier in dark glass.
      float saturation = max(spreadRGB.x, max(spreadRGB.y, spreadRGB.z));
      float gray = (1.0 - smoothstep(0.006, 0.045, saturation)) * smoothstep(0.025, 0.14, contrast);
      float midtones = smoothstep(0.365, 0.735, tone) * (1.0 - smoothstep(0.79, 1.0, tone));
      float neutralBias = q.glass_dark ? -0.118 * midtones - 0.019 * tone
          : 0.104 * (1.0 - smoothstep(0.025, 0.40, tone)) + 0.007 - 0.015 * midtones;
      float correction = mix(weight * bias, neutralBias, gray);
      regular = saturate(regular + mix(inside, 1.0, gray) * correction);
      // Average the displaced ray across the steep part of the lens.
      float flank = gray * abs(normal.x) * (1.0 - smoothstep(0.6, 2.4, -distance / q.glass_scale));
      float soft = dot(backdrop.sample(linear, sampleAt / textureSize, level(log2(max(1.0, (q.glass_dark ? 8.0 : 2.5) * q.glass_scale)))).rgb, luma);
      // Near the silhouette, narrow reflected detail fades into a
      // broader sample. Retain a little of the unbent backdrop there.
      float inset = -distance / q.glass_scale;
      float sharp = smoothstep(0.0, 1.25, inset);
      float fine = dot(detail, luma);
      // Estimate exposure across the face, independent of the refracted ray.
      // Preserve the existing response on flat fills, deep shadows and color.
      float3 left = backdrop.sample(linear, (center - 0.5 * arm) / textureSize, level(broad)).rgb;
      float3 right = backdrop.sample(linear, (center + 0.5 * arm) / textureSize, level(broad)).rgb;
      float3 spreadInner = max(abs(left - left.yzx), abs(right - right.yzx));
      float chromatic = max(saturation, max(spreadInner.x, max(spreadInner.y, spreadInner.z)));
      float low = min(min(levels.x, levels.y), min(levels.z, min(dot(left, luma), dot(right, luma))));
      float high = max(max(levels.x, levels.y), max(levels.z, max(dot(left, luma), dot(right, luma))));
      float exposure = dot((a + b + c + left + right) * 0.2, luma);
      float neutralField = 1.0 - smoothstep(0.006, 0.045, max(chromatic, range));
      float bright = smoothstep(0.39, 0.47, exposure) * smoothstep(0.19, 0.27, low)
                   * smoothstep(0.54, 0.63, high) * smoothstep(0.055, 0.15, high - low)
                   * neutralField;
      float response = q.glass_dark
          ? 0.076 + tone * (1.35 + tone * (-1.176 + 0.386 * tone)) + 0.40 * (fine - tone)
          : 0.83 + tone * (-0.32 + 0.51 * tone) + 0.38 * (fine - tone);
      regular = mix(regular, float3(response) + (regular - dot(regular, luma)), bright * inside);
      float edgeTone = q.glass_dark
          ? 0.19 + 0.23 * soft + 0.15 * (1.0 - sharp) + mix(0.08, 0.32, sharp) * fine
          : 0.76 + 0.15 * soft + mix(-0.20, 0.07, sharp) * fine;
      // Keep some of the broad ray so settled high-contrast edges
      // retain their shading as the sharp reflection passes.
      float broadBias = q.glass_dark ? 0.68 * (0.12 + 0.62 * soft - dot(regular, luma)) : 0.36 * (soft - tone);
      regular = saturate(regular + flank * mix(float3(broadBias), float3(edgeTone) - regular, 0.65));
      // Fine detail is reflected more strongly just inside the silhouette.
      float shoulder = smoothstep(0.13, 0.84, inset);
      float glint = q.glass_dark
          ? 0.385 - 0.108 * shoulder + (0.205 + 0.18 * shoulder) * fine
          : 0.815 - 0.12 * shoulder + (-0.07 + 0.25 * shoulder) * fine;
      // A second, broad ray points outwards. Bound it by the snapshot reach.
      float fieldLight = smoothstep(0.18, 0.40, exposure) * smoothstep(0.095, 0.23, high - low) * neutralField;
      float reflectance = fieldLight * abs(normal.x) * (1.0 - smoothstep(0.8, 1.9, inset));
      regular = mix(regular, float3(glint), reflectance);
      if (reflectance > 0.0 && inset < 1.30 && q.glass_bend > 0.0) {
        float outward = min(q.glass_bend, max(0.0, min(halfSize.x, halfSize.y) + 5.0 * distance));
        float3 reflected = backdrop.sample(linear, (pixel + normal * outward) / textureSize, level(broad)).rgb;
        float gain = (q.glass_dark ? 0.30 : 0.43) * saturate(1.0 - inset / 1.30);
        regular += (dot(reflected, luma) - 0.43) * gain * reflectance * highlight;
      }
      coverage = saturate(coverage - 0.10 * regularMix * (1.0 - frostedMix) * reflectance * (1.0 - smoothstep(0.05, 0.35, inset)));
      coverage = saturate(coverage - 0.078 * regularMix * (1.0 - frostedMix) * flank * (1.0 - smoothstep(0.10, 0.40, inset)));
    }
    // Active Regular toolbars: fit side falloff on flat colors and detail on shifted stripes.
    if (group) {
      float interior = saturate(-distance / (12.0 * q.glass_scale));
      float3 chroma = regular - dot(regular, luma);
      float3 correction = q.glass_dark ? 0.03 * chroma + (-1.25 + 3.0 * interior) / 255.0
                                       : 0.12 * chroma + (-7.0 + 3.0 * interior) / 255.0;
      float3 contrast = detail - color;
      // Retain the solid material on quiet backdrops. Fine detail follows the displaced sample.
      float amount = smoothstep(0.0025, 0.04, dot(contrast, contrast));
      float d = dot(detail, luma), w = dot(color, luma);
      float3 textured = q.glass_dark ? 0.72 * detail - 0.30 * d - 0.07 * color + 0.14 * w + 0.228
                                       : 0.61 * detail - 0.39 * d + 0.58 * color - 0.22 * w + 0.453;
      // Saturated surrounds contribute more broad color in dark mode and finer detail in light mode.
      float3 rich = q.glass_dark ? 0.48 * detail - 0.12 * d + 0.62 * color - 0.30 * w + 0.126
                                 : 1.04 * detail - 0.56 * d + 0.17 * color - 0.03 * w + 0.438;
      // Keep the original response where several different hues cross the lens.
      float3 meanChroma = color - dot(color, float3(1.0 / 3.0));
      float variance = energy - dot(meanChroma, meanChroma);
      float uniformHue = 1.0 - smoothstep(0.008, 0.026, variance);
      textured = mix(textured, rich, uniformHue * smoothstep(0.22, 0.35, range));
      amount = mix(amount, smoothstep(0.0002, 0.005, dot(contrast, contrast)), neutral);
      float ink = q.glass_dark ? 0.42 * d + 0.185 : 0.32 * d + 0.69;
      textured = mix(textured, ink + 0.7 * (detail - d) + 0.4 * (color - w), neutral);
      regular = saturate(mix(regular + correction, textured, amount));
      // Preserve broad color through repeated filtering in dim, textured regions.
      // Flat fills and boundaries with opposing hues keep their calibrated response.
      if (q.glass_dark) {
        float dim = 1.0 - smoothstep(0.28, 0.42, w);
        float texture = uniformHue * smoothstep(0.0002, 0.002, variance);
        float gain = dim * texture * smoothstep(0.10, 0.22, range) * (1.0 - smoothstep(0.28, 0.40, range));
        regular = saturate(regular + gain * (0.32 * meanChroma - 0.018));
      }
      // The same narrow highlight carries more color in Aqua and less in Dark Aqua.
      // Compare local chroma to the broad sample, preserving paper and multi-hue edges.
      float3 deltaChroma = contrast - dot(contrast, float3(1.0 / 3.0));
      float isolated = uniformHue * (1.0 - neutral) * smoothstep(0.007, 0.055, dot(deltaChroma, deltaChroma));
      float polarity = 0.54 * smoothstep(0.08, 0.32, d - w) - 0.27 * smoothstep(0.08, 0.32, w - d);
      regular = saturate(regular + (q.glass_dark ? -1.0 : 1.0) * isolated * polarity * (contrast - 0.68 * (d - w)));
      // As in glass.wgsl, use the chroma of the brighter or darker part of
      // a muted backdrop without taking another sample of the previous layer.
      float3 covariance = chromaLuma - meanChroma * w;
      float muted = uniformHue * (1.0 - smoothstep(0.06, 0.26, range));
      float3 tint = (q.glass_dark ? -6.0 : 4.0) * muted * covariance;
      regular = saturate(regular + groupFace * clamp(tint, float3(-0.08), float3(0.08)));
      // Match the outward group ray in glass.wgsl. Unlike the refracted
      // detail it sees a broad patch beyond the local contour.
      float inset = -distance / rimScale;
      float extent = diffusion > 0.0 ? 2.0 : 1.1;
      if (groupWeight > 0.0 && inset < extent && q.glass_bend > 0.0 && highlight > 0.0) {
        float outward = min(q.glass_bend, 0.70 * radius);
        float broad = log2(max(1.0, 8.0 * q.glass_scale));
        float3 reflected = backdrop.sample(linear, (pixel + normal * outward) / textureSize, level(broad)).rgb;
        float3 delta = reflected - detail;
        float levelDelta = dot(delta, luma);
        float gain = q.glass_dark ? 0.21 : 0.16 - 0.09 * neutral;
        // Avoid a second moving edge when opposing hues meet.
        float agreement = 1.0 - smoothstep(0.003, 0.012, variance);
        float3 diffuse = -0.10 * (regular - dot(regular, luma));
        float3 response = mix(diffuse, gain * levelDelta + 0.34 * (delta - levelDelta), agreement);
        float amount = saturate(q.glass_bend / max(radius, q.glass_scale));
        float weight = (1.0 - smoothstep(0.2, 1.1, inset)) * highlight * amount;
        float3 reflection = weight * response;
        if (diffusion > 0.0) {
          // Reuse the two broad samples. Suppress competing colors and keep a narrow ink crest.
          float3 bounce = reflected - color;
          float light = dot(bounce, luma);
          float3 fill = q.glass_dark ? 0.10 * bounce : 0.14 * light + 0.17 * (bounce - light);
          float shoulder = (1.0 - smoothstep(0.0, 2.0, inset)) * agreement * (1.0 - neutral);
          float ink = neutral * smoothstep(0.0, 0.02, abs(w - d) + abs(levelDelta));
          float crest = ink * (q.glass_dark ? 0.036 : -0.004) * (1.0 - smoothstep(0.3, 0.9, inset));
          reflection += diffusion * highlight * amount * (shoulder * fill + crest);
        }
        regular = saturate(regular + reflection);
      }
    }
    color = mix(mix(clear, regular, regularMix), frosted, frostedMix);
  } else {
    color = clear;
  }
  if (!continuous && capsuleWeight > 0.0) {
    // Keep the hue of the face in the outer two points of the reflection.
    rimWeight = capsuleWeight * (1.0 - smoothstep(1.0, 2.0, -distance / rimScale));
  }
  float3 faceColor = color;
  color *= 1.0 - 0.06 * (1.0 - rimWeight) * (1.0 - facing) * line;
  float3 lit = mix(color, float3(1.0), strength * facing * max(line * highlight, glow * haloGain));
  // Preserve the hue of the Clear reflection before the contrast transform.
  // Fade back to the existing halo inside the outer two points.
  if (q.glass_increased_contrast != 0 && !minify && regularMix < 1.0) {
      float inset = max(-distance / q.glass_scale, 0.0);
      float crest = facing * saturate(2.0 * (1.05 - inset));
      float halo = 0.25 * facing * facing * exp(-0.5 * inset);
      float3 reflection = faceColor + (0.02 + 0.40 * faceColor) * crest + halo;
      float weight = (1.0 - regularMix) * saturate(2.0 * (1.75 - inset));
      lit = mix(lit, reflection, weight);
  } else if (clearRim) {
    // The Clear crest follows the hue beneath it. Its broad halo peaks at mid-gray.
    float n = abs(normal.y);
    float n2 = n * n;
    float n8 = n2 * n2 * n2 * n2;
    // The reflection sits slightly farther inside near the shoulders of the curve.
    float shift = 0.53 * smoothstep(0.84, 0.99, n) * (1.0 - smoothstep(0.99, 1.0, n));
    float inset = -distance / rimScale - shift;
    float crest = 0.5 * n2 * (1.0 + n8) * saturate(2.0 * (1.05 - inset));
    float3 peak = (0.315 + 0.565 * faceColor) * crest;
    float3 halo = (0.064 + 0.47 * min(faceColor, 1.0 - faceColor)) * n8 * exp(-max(inset, 0.0) / 2.0);
    lit = mix(saturate(faceColor + max(peak * highlight, halo * haloGain)), lit, regularMix);
    coverage = saturate(0.5 - distance - shift * q.glass_scale * (1.0 - regularMix));
    shadow = 0.57 * (1.0 - n) * (1.0 - n) * (1.0 - regularMix);
  }
  // In light high contrast the Regular reflection follows the face tint
  // and fades quickly around the shoulders. Crossfade both highlights.
  if (q.glass_increased_contrast != 0 && !q.glass_dark && !minify) {
    float inset = -min(distance, 0.0) / rimScale;
    float weight = regularMix * (1.0 - frostedMix) * saturate(4.0 * (2.0 - inset));
    float3 crest = (0.125 + 0.22 * faceColor) * saturate(2.0 * (1.12 - inset));
    float3 halo = (0.03 + 0.175 * faceColor) * exp(-0.5 * inset);
    float3 reflection = faceColor + facing * facing * facing * (crest + halo);
    lit = mix(lit, reflection, weight);
    facing *= 1.0 - weight;
  }
  if (rimWeight > 0.0) {
    // The narrow reflection preserves the underlying hue. Its halo is more directional.
    float inset = -min(distance, 0.0) / rimScale;
    float vertical = abs(normal.y);
    float peak = q.glass_dark ? 0.36 - 0.025 * normal.y : 0.245;
    if (button) peak = q.glass_dark ? 0.47 : 0.31;
    float reflection = peak * vertical * vertical * saturate(2.5 * (1.10 - inset));
    float halo = (q.glass_dark ? 0.16 : 0.11) * facing * facing * exp(-inset / 3.0);
    float3 tint = q.glass_dark && !button ? mix(color, float3(0.42), 0.28) : color;
    if (continuous) {
      // Short shoulders spread the neutral crest over the first point.
      // At 1x the first pixel integrates the full width of the crest.
      float chroma = max(color.r, max(color.g, color.b)) - min(color.r, min(color.g, color.b));
      float gray = 1.0 - smoothstep(0.015, 0.105, chroma);
      float roundness = 1.0 - smoothstep(1.0, 1.55, max(memberHalf.x, memberHalf.y) / radius);
      float coarse = saturate(2.0 - q.glass_scale);
      float level = q.glass_dark ? 0.009 : -0.020;
      float compact = q.glass_dark ? gray * roundness : 0.0;
      // Keep a partially covered shoulder visible beside the dark keyline.
      coverage += 0.42 * coarse * compact * coverage * (1.0 - coverage);
      float n2 = normal.y * normal.y;
      color += float3(gray * level - compact * 0.008 * saturate(2.5 - inset));
      tint = mix(tint, color, gray);
      peak = q.glass_dark ? 0.58 : 0.35;
      float neutral_peak = (q.glass_dark ? 0.54 : 0.37) - 0.13 * roundness;
      peak = mix(peak, neutral_peak * (1.0 - 0.17 * coarse * (1.0 - roundness)), gray);
      reflection = peak * normal.y * normal.y * saturate(2.0 * (1.05 + 0.11 * gray * roundness - inset));
      reflection *= mix(1.0, n2, compact);
      halo = (q.glass_dark ? 0.21 : 0.095) * facing * facing * exp(-inset / 2.1) * mix(1.0, n2, compact);
    }
    if (button && q.glass_dark) {
      // A neutral reflection stays visible on charcoal. Colored faces carry
      // their hue into the crest, which falls away inside the first point.
      float chroma = max(color.r, max(color.g, color.b)) - min(color.r, min(color.g, color.b));
      tint = mix(float3(0.55), color, smoothstep(0.04, 0.24, chroma));
      reflection = peak * vertical * vertical * saturate(2.0 * (1.04 - inset));
    }
    lit = mix(lit, saturate(color + tint * max(reflection * highlight, halo * haloGain)), rimWeight);
  }
  if (minify) {
    // The dark side rim opens into a bright reflection along the horizontal edges.
    float inset = -distance / rimScale;
    float edge = 1.0 - smoothstep(0.65, 1.1, inset);
    float crest = 1.0 - smoothstep(0.25, 1.0, abs(inset - 1.0));
    lit = mix(lit, float3(1.0), 0.30 * facing * crest * highlight);
    lit *= 1.0 - edge * mix(0.65, q.glass_dark ? 0.04 : 0.38, facing);
  }
  color = lit;
  if (q.glass_increased_contrast != 0) {
    float2 regularFit = q.glass_dark ? float2(0.33419, -2.472/255.0) : float2(0.38221, 152.344/255.0);
    float2 frostedFit = q.glass_dark ? float2(0.17025, 19.152/255.0) : float2(0.18936, 195.239/255.0);
    float2 fit = mix(mix(float2(0.41967, -7.288/255.0), regularFit, regularMix), frostedFit, frostedMix);
    color = saturate(color * fit.x + fit.y);
    // Highlight amplitude, decay length and inset of the antialiased edge in points.
    float3 regularEdge = q.glass_dark ? float3(0.304, 0.671, 0.027) : float3(1, 0.685, 0.012);
    float3 frostedEdge = q.glass_dark ? float3(0.317, 0.709, 0) : float3(1, 1.56, 0);
    float3 edge = mix(mix(float3(0.294, 0.247, 0.086), regularEdge, regularMix), frostedEdge, frostedMix);
    color = mix(color, float3(1), edge.x * facing * exp(min(distance, 0.0) / (q.glass_scale * edge.y)));
    coverage = saturate(0.5 - distance - edge.z * q.glass_scale);
  }
  float alpha = coverage + (1.0 - coverage) * shadow;
  float3 face = saturate(glass_saturation(color, saturation) + q.glass_brightness);
  return float4(face * (coverage / max(alpha, 1e-6)), alpha * q.background.solid.a);
}
