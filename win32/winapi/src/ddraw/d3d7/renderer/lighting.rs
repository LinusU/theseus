use super::{Device, argb, gpu};
use crate::ddraw::d3d7::{D3DLIGHT7, D3DMATERIAL7, mat_mul};

type Vector = [f32; 3];

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

struct Light {
    state: D3DLIGHT7,
    position: Vector,
    direction: Vector,
    cone: [f32; 2],
}

impl Light {
    fn new(state: D3DLIGHT7, view: [f32; 16]) -> Self {
        Self {
            state,
            position: transform(state.position, view, 1.0),
            direction: normalize(transform(state.direction, view, 0.0)),
            cone: [(state.theta * 0.5).cos(), (state.phi * 0.5).cos()],
        }
    }

    fn contribution(&self, vertex: Vector) -> Option<(Vector, f32)> {
        if self.state.kind == 3 {
            return Some((self.direction.map(|value| -value), 1.0));
        }

        let to_light = std::array::from_fn(|i| self.position[i] - vertex[i]);
        let distance = dot(to_light, to_light).sqrt();
        if distance > self.state.range {
            return None;
        }
        let direction = normalize(to_light);
        let [constant, linear, quadratic] = self.state.attenuation;
        let attenuation = (constant + linear * distance + quadratic * distance * distance).recip();
        if self.state.kind == 1 {
            return Some((direction, attenuation));
        }

        let cosine = -dot(self.direction, direction);
        let [inner, outer] = self.cone;
        if cosine >= inner {
            Some((direction, attenuation))
        } else if cosine <= outer {
            None
        } else {
            let spot = ((cosine - outer) / (inner - outer)).powf(self.state.falloff);
            Some((direction, attenuation * spot))
        }
    }
}

pub(super) struct Lighting {
    world_view: [f32; 16],
    normal_transform: [Vector; 3],
    lights: Vec<Light>,
    material: D3DMATERIAL7,
    sources: [u32; 4],
    ambient: [f32; 4],
    normalize_normals: bool,
    specular: bool,
    local_viewer: bool,
}

impl Lighting {
    pub(super) fn for_draw(device: &Device, fvf: u32) -> Option<Self> {
        let state = |name, default| device.render_states.get(&name).copied().unwrap_or(default);
        if fvf & 0x401e != 0x0012 || state(137, 1) == 0 {
            return None;
        }
        let world = device.transforms.get(&1).copied().unwrap_or(IDENTITY);
        let view = device.transforms.get(&2).copied().unwrap_or(IDENTITY);
        let world_view = mat_mul(world, view);
        let [x, y, z] =
            std::array::from_fn(|row| std::array::from_fn(|column| world_view[row * 4 + column]));
        let cofactors = [cross(y, z), cross(z, x), cross(x, y)];
        let determinant = dot(x, cofactors[0]);
        let normal_transform = if determinant == 0.0 || !determinant.is_finite() {
            [x, y, z]
        } else {
            cofactors.map(|row| row.map(|value| value / determinant))
        };

        let mut active_lights: Vec<_> = device
            .lights
            .iter()
            .filter(|(index, light)| {
                device.lights_enabled.get(index).copied().unwrap_or(false)
                    && matches!(light.kind, 1..=3)
            })
            .collect();
        active_lights.sort_unstable_by_key(|(index, _)| **index);
        let lights = active_lights
            .into_iter()
            .map(|(_, light)| Light::new(*light, view))
            .collect();
        let sources = if state(141, 1) == 0 {
            [0; 4]
        } else {
            [state(145, 1), state(146, 2), state(147, 0), state(148, 0)]
        };
        let material = device.material.unwrap_or(D3DMATERIAL7 {
            diffuse: [1.0; 4],
            ..Default::default()
        });
        Some(Self {
            world_view,
            normal_transform,
            lights,
            material,
            sources,
            ambient: argb(state(139, 0)),
            normalize_normals: state(143, 0) != 0,
            specular: state(29, 0) != 0,
            local_viewer: state(142, 1) != 0,
        })
    }

    pub(super) fn shade(
        &self,
        position: Vector,
        normal: Vector,
        fvf: u32,
        vertex: &mut gpu::Vertex,
    ) {
        let material = |source, value| match source {
            1 if fvf & 0x40 != 0 => vertex.color,
            2 if fvf & 0x80 != 0 => vertex.specular,
            _ => value,
        };
        let [diffuse, specular, ambient, emissive] = [
            self.material.diffuse,
            self.material.specular,
            self.material.ambient,
            self.material.emissive,
        ];
        let diffuse = material(self.sources[0], diffuse);
        let specular = material(self.sources[1], specular);
        let ambient = material(self.sources[2], ambient);
        let emissive = material(self.sources[3], emissive);
        let mut color: Vector = std::array::from_fn(|i| emissive[i] + self.ambient[i] * ambient[i]);
        let mut highlights: Vector = [0.0; 3];
        let position = transform(position, self.world_view, 1.0);
        let normal = std::array::from_fn(|i| {
            normal[0] * self.normal_transform[0][i]
                + normal[1] * self.normal_transform[1][i]
                + normal[2] * self.normal_transform[2][i]
        });
        let normal = if self.normalize_normals {
            normalize(normal)
        } else {
            normal
        };
        let eye = if self.local_viewer {
            normalize(position.map(|v| -v))
        } else {
            [0.0, 0.0, -1.0]
        };
        for light in &self.lights {
            let Some((direction, attenuation)) = light.contribution(position) else {
                continue;
            };
            let diffuse_intensity = dot(normal, direction).max(0.0);
            let specular_intensity = if self.specular && diffuse_intensity > 0.0 {
                let half = normalize(std::array::from_fn(|i| direction[i] + eye[i]));
                dot(normal, half).max(0.0).powf(self.material.power)
            } else {
                0.0
            };
            for i in 0..3 {
                color[i] += attenuation
                    * (ambient[i] * light.state.ambient[i]
                        + diffuse[i] * light.state.diffuse[i] * diffuse_intensity);
                highlights[i] +=
                    attenuation * specular[i] * light.state.specular[i] * specular_intensity;
            }
        }
        let [r, g, b] = color.map(|value| value.clamp(0.0, 1.0));
        vertex.color = [r, g, b, diffuse[3].clamp(0.0, 1.0)];
        vertex.specular[..3].copy_from_slice(&highlights.map(|value| value.clamp(0.0, 1.0)));
    }
}

fn transform(vector: Vector, matrix: [f32; 16], w: f32) -> Vector {
    std::array::from_fn(|i| {
        vector[0] * matrix[i]
            + vector[1] * matrix[4 + i]
            + vector[2] * matrix[8 + i]
            + w * matrix[12 + i]
    })
}

fn dot(a: Vector, b: Vector) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(vector: Vector) -> Vector {
    let len = dot(vector, vector).sqrt();
    if len == 0.0 || !len.is_finite() {
        [0.0; 3]
    } else {
        vector.map(|component| component / len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_light_uses_vertex_normal_distance_and_material() {
        let mut device = Device::new(0, 0);
        device.material = Some(D3DMATERIAL7 {
            diffuse: [0.8, 0.6, 0.4, 0.75],
            emissive: [0.1, 0.1, 0.1, 0.0],
            ..Default::default()
        });
        device.lights.insert(
            0,
            D3DLIGHT7 {
                kind: 1,
                diffuse: [1.0; 4],
                specular: [0.0; 4],
                ambient: [0.0; 4],
                position: [0.0, 0.0, 2.0],
                direction: [0.0; 3],
                range: 3.0,
                falloff: 0.0,
                attenuation: [0.0, 1.0, 0.0],
                theta: 0.0,
                phi: 0.0,
            },
        );
        device.lights_enabled.insert(0, true);
        let lighting = Lighting::for_draw(&device, 0x12).unwrap();
        let mut vertex = gpu::Vertex::default();
        lighting.shade([0.0; 3], [0.0, 0.0, 1.0], 0x12, &mut vertex);
        for (actual, expected) in vertex.color.into_iter().zip([0.5, 0.4, 0.3, 0.75]) {
            assert!((actual - expected).abs() < 1e-6);
        }
        lighting.shade([0.0; 3], [0.0, 0.0, -1.0], 0x12, &mut vertex);
        assert_eq!(vertex.color, [0.1, 0.1, 0.1, 0.75]);
        lighting.shade([0.0, 0.0, -2.0], [0.0, 0.0, 1.0], 0x12, &mut vertex);
        assert_eq!(vertex.color, [0.1, 0.1, 0.1, 0.75]);
    }
}
