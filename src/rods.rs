use bevy::input::mouse::MouseMotion;
use bevy::prelude::*;
use bevy::sprite::{MaterialMesh2dBundle, Mesh2dHandle};
use rand::Rng;

// --- Constants ---
const PARTICLE_COUNT: usize = 8000; // Increased count!
const ROD_COUNT: usize = 100;
const TYPES_COUNT: usize = 6;
const WORLD_WIDTH: f32 = 4000.0;
const WORLD_HEIGHT: f32 = 2000.0;
const INTERACTION_RADIUS: f32 = 50.0; // Slightly tighter for performance
const CELL_SIZE: f32 = INTERACTION_RADIUS;
const FORCE_FACTOR: f32 = 10.0;
const FRICTION: f32 = 0.5;
const DT_MULTIPLIER: f32 = 0.02;
const REPULSION_RADIUS: f32 = 12.0;
const ROD_LENGTH: f32 = 50.0;
const ROD_WIDTH: f32 = 4.0;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Emergent Garden - Linked Cell List Optimization".into(),
                resolution: (1280.0, 900.0).into(),
                present_mode: bevy::window::PresentMode::AutoNoVsync,
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(Color::BLACK))
        .insert_resource(SimulationRules::random())
        .insert_resource(SpatialGrid::new())
        .insert_resource(RodSnapshot::default())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                prepare_spatial_acceleration,
                prepare_rod_snapshot,
                simulation_step,
                integrate_rods,
                handle_wrapping,
                handle_camera_zoom,
                handle_camera_pan,
            )
                .chain(),
        )
        .run();
}

// --- Components ---
#[derive(Component)]
struct Particle {
    type_id: usize,
}

#[derive(Component)]
struct Rod {
    type_id: usize,
    angle: f32,
}

#[derive(Component)]
struct Velocity(Vec2);

#[derive(Component)]
struct MainCamera;

// --- Resources ---

#[derive(Clone, Copy)]
struct ParticleData {
    pos: Vec2,
    type_id: usize,
}

#[derive(Resource, Default)]
struct RodSnapshot {
    data: Vec<RodData>,
}

#[derive(Clone, Copy)]
struct RodData {
    pos: Vec2,
    angle: f32,
    type_id: usize,
}

// --- OPTIMIZATION: Linked Cell List Grid ---
#[derive(Resource)]
struct SpatialGrid {
    // Maps cell_index -> first particle index
    head: Vec<i32>,
    // Maps particle_index -> next particle index in the same cell
    next: Vec<i32>,
    // Cache of particle data for parallel reading
    particles: Vec<ParticleData>,
    cols: usize,
    rows: usize,
}

impl SpatialGrid {
    fn new() -> Self {
        let cols = (WORLD_WIDTH / CELL_SIZE).ceil() as usize;
        let rows = (WORLD_HEIGHT / CELL_SIZE).ceil() as usize;
        let cell_count = cols * rows;

        Self {
            head: vec![-1; cell_count],
            next: vec![-1; PARTICLE_COUNT], // Fixed size!
            particles: Vec::with_capacity(PARTICLE_COUNT),
            cols,
            rows,
        }
    }

    // Fast reset: Only need to clear 'head' and 'particles'.
    // 'next' gets overwritten anyway.
    fn clear(&mut self) {
        self.head.fill(-1);
        self.particles.clear();
    }
}

#[derive(Resource)]
struct SimulationRules {
    attraction_matrix: [[f32; TYPES_COUNT]; TYPES_COUNT],
    colors: [Color; TYPES_COUNT],
}

impl SimulationRules {
    fn random() -> Self {
        let mut rng = rand::thread_rng();
        let mut matrix = [[0.0; TYPES_COUNT]; TYPES_COUNT];
        for i in 0..TYPES_COUNT {
            for j in 0..TYPES_COUNT {
                matrix[i][j] = rng.gen_range(-1.0..1.0);
            }
        }
        let colors = [
            Color::srgb(1.0, 0.2, 0.2),
            Color::srgb(0.2, 1.0, 0.2),
            Color::srgb(0.2, 0.2, 1.0),
            Color::srgb(1.0, 1.0, 0.2),
            Color::srgb(0.2, 1.0, 1.0),
            Color::srgb(1.0, 0.2, 1.0),
        ];
        Self {
            attraction_matrix: matrix,
            colors,
        }
    }
}

// --- Systems ---

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    rules: Res<SimulationRules>,
) {
    commands.spawn((Camera2dBundle::default(), MainCamera));
    let mut rng = rand::thread_rng();

    // Particles
    let circle_mesh: Mesh2dHandle = meshes.add(Circle::new(2.0)).into();
    for _ in 0..PARTICLE_COUNT {
        let type_id = rng.gen_range(0..TYPES_COUNT);
        let x = rng.gen_range(-WORLD_WIDTH / 2.0..WORLD_WIDTH / 2.0);
        let y = rng.gen_range(-WORLD_HEIGHT / 2.0..WORLD_HEIGHT / 2.0);

        commands.spawn((
            MaterialMesh2dBundle {
                mesh: circle_mesh.clone(),
                material: materials.add(rules.colors[type_id]),
                transform: Transform::from_xyz(x, y, 0.0),
                ..default()
            },
            Particle { type_id },
            Velocity(Vec2::ZERO),
        ));
    }

    // Rods
    let rod_mesh: Mesh2dHandle = meshes.add(Rectangle::new(ROD_LENGTH, ROD_WIDTH)).into();
    for _ in 0..ROD_COUNT {
        let type_id = rng.gen_range(0..TYPES_COUNT);
        let x = rng.gen_range(-WORLD_WIDTH / 2.0..WORLD_WIDTH / 2.0);
        let y = rng.gen_range(-WORLD_HEIGHT / 2.0..WORLD_HEIGHT / 2.0);
        let angle = rng.gen_range(0.0..std::f32::consts::TAU);

        commands.spawn((
            MaterialMesh2dBundle {
                mesh: rod_mesh.clone(),
                material: materials.add(rules.colors[type_id].with_luminance(2.0)),
                transform: Transform::from_xyz(x, y, -1.0)
                    .with_rotation(Quat::from_rotation_z(angle)),
                ..default()
            },
            Rod { type_id, angle },
            Velocity(Vec2::ZERO),
        ));
    }
}

// === OPTIMIZED GRID BUILDER ===
fn prepare_spatial_acceleration(
    mut grid: ResMut<SpatialGrid>,
    query: Query<(&Transform, &Particle)>,
) {
    // 1. Clear only the head array (very fast memset)
    grid.clear();

    // 2. Snapshot particles
    for (transform, particle) in query.iter() {
        grid.particles.push(ParticleData {
            pos: transform.translation.xy(),
            type_id: particle.type_id,
        });
    }

    // 3. Build Linked List
    // Unbundle to avoid borrow checker issues
    let grid = grid.into_inner();
    let cols = grid.cols;
    let particles = &grid.particles;
    let head = &mut grid.head;
    let next = &mut grid.next;

    for (index, p_data) in particles.iter().enumerate() {
        let x = (p_data.pos.x + WORLD_WIDTH / 2.0).clamp(0.0, WORLD_WIDTH - 0.1);
        let y = (p_data.pos.y + WORLD_HEIGHT / 2.0).clamp(0.0, WORLD_HEIGHT - 0.1);

        let col = (x / CELL_SIZE) as usize;
        let row = (y / CELL_SIZE) as usize;
        let cell_idx = row * cols + col;

        if cell_idx < head.len() {
            // Point this particle to whatever was previously at the head
            next[index] = head[cell_idx];
            // Make this particle the new head
            head[cell_idx] = index as i32;
        }
    }
}

fn prepare_rod_snapshot(mut snapshot: ResMut<RodSnapshot>, query: Query<(&Transform, &Rod)>) {
    snapshot.data.clear();
    for (t, r) in query.iter() {
        snapshot.data.push(RodData {
            pos: t.translation.xy(),
            angle: r.angle,
            type_id: r.type_id,
        });
    }
}

fn closest_point_on_segment(p: Vec2, a: Vec2, b: Vec2) -> Vec2 {
    let ab = b - a;
    let t = (p - a).dot(ab) / ab.length_squared().max(0.0001);
    a + ab * t.clamp(0.0, 1.0)
}

fn simulation_step(
    rules: Res<SimulationRules>,
    grid: Res<SpatialGrid>,
    snapshot: Res<RodSnapshot>,
    mut query: Query<(&Transform, &Particle, &mut Velocity)>,
) {
    let rod_data = &snapshot.data;

    query
        .par_iter_mut()
        .for_each(|(transform, particle_a, mut velocity_a)| {
            let pos_a = transform.translation.xy();
            let mut total_force = Vec2::ZERO;

            let x = (pos_a.x + WORLD_WIDTH / 2.0).clamp(0.0, WORLD_WIDTH - 0.1);
            let y = (pos_a.y + WORLD_HEIGHT / 2.0).clamp(0.0, WORLD_HEIGHT - 0.1);
            let center_col = (x / CELL_SIZE) as i32;
            let center_row = (y / CELL_SIZE) as i32;

            // Pre-calculate row offsets to avoid multiply in inner loop
            let row_count = grid.rows as i32;
            let col_count = grid.cols as i32;

            for dy in -1..=1 {
                for dx in -1..=1 {
                    let mut r = center_row + dy;
                    let mut c = center_col + dx;
                    if r < 0 {
                        r = row_count - 1;
                    } else if r >= row_count {
                        r = 0;
                    }
                    if c < 0 {
                        c = col_count - 1;
                    } else if c >= col_count {
                        c = 0;
                    }

                    let cell_idx = (r * col_count + c) as usize;

                    // === TRAVERSE LINKED LIST ===
                    let mut other_idx = grid.head[cell_idx];
                    while other_idx != -1 {
                        let idx = other_idx as usize;
                        let other_particle = grid.particles[idx];

                        // Move to next particle immediately for the next loop iteration
                        other_idx = grid.next[idx];

                        let mut delta = other_particle.pos - pos_a;

                        // Manual unrolled wrap checks (faster than function call)
                        if delta.x > WORLD_WIDTH * 0.5 {
                            delta.x -= WORLD_WIDTH;
                        } else if delta.x < -WORLD_WIDTH * 0.5 {
                            delta.x += WORLD_WIDTH;
                        }
                        if delta.y > WORLD_HEIGHT * 0.5 {
                            delta.y -= WORLD_HEIGHT;
                        } else if delta.y < -WORLD_HEIGHT * 0.5 {
                            delta.y += WORLD_HEIGHT;
                        }

                        let dist_sq = delta.length_squared();
                        if dist_sq > 0.001 && dist_sq < INTERACTION_RADIUS * INTERACTION_RADIUS {
                            let dist = dist_sq.sqrt();
                            let dir = delta / dist;

                            if dist < REPULSION_RADIUS {
                                let force = -4.0 * (1.0 - dist / REPULSION_RADIUS);
                                total_force += dir * force;
                            } else {
                                let force_strength = rules.attraction_matrix[particle_a.type_id]
                                    [other_particle.type_id];
                                let dist_factor = 1.0
                                    - (dist - REPULSION_RADIUS)
                                        / (INTERACTION_RADIUS - REPULSION_RADIUS);
                                total_force += dir * force_strength * dist_factor.max(0.0);
                            }
                        }
                    }
                }
            }

            // 2. PARTICLE <-> ROD
            // Optimization: Only check rods if within bounding box?
            // For 40 rods, brute force is actually faster than building a BVH structure.
            for rod in rod_data {
                let mut rod_pos = rod.pos;
                let mut delta_center = rod_pos - pos_a;

                // Rod Wrapping
                if delta_center.x > WORLD_WIDTH * 0.5 {
                    delta_center.x -= WORLD_WIDTH;
                    rod_pos.x -= WORLD_WIDTH;
                } else if delta_center.x < -WORLD_WIDTH * 0.5 {
                    delta_center.x += WORLD_WIDTH;
                    rod_pos.x += WORLD_WIDTH;
                }
                if delta_center.y > WORLD_HEIGHT * 0.5 {
                    delta_center.y -= WORLD_HEIGHT;
                    rod_pos.y -= WORLD_HEIGHT;
                } else if delta_center.y < -WORLD_HEIGHT * 0.5 {
                    delta_center.y += WORLD_HEIGHT;
                    rod_pos.y += WORLD_HEIGHT;
                }

                let half_len = ROD_LENGTH / 2.0;
                // Optimization: Precompute sin/cos in RodData?
                // For now, computing here is acceptable for low rod count.
                let (sin, cos) = rod.angle.sin_cos();
                let dir_vec = Vec2::new(cos, sin);

                let start = rod_pos - dir_vec * half_len;
                let end = rod_pos + dir_vec * half_len;
                let closest = closest_point_on_segment(pos_a, start, end);

                let delta = closest - pos_a;
                let dist_sq = delta.length_squared();

                if dist_sq > 0.001 && dist_sq < INTERACTION_RADIUS * INTERACTION_RADIUS {
                    let dist = dist_sq.sqrt();
                    let dir = delta / dist;
                    let rod_repel_rad = ROD_WIDTH + 2.0;

                    if dist < rod_repel_rad {
                        let force = -5.0 * (1.0 - dist / rod_repel_rad);
                        total_force += dir * force;
                    } else {
                        let force_strength =
                            rules.attraction_matrix[particle_a.type_id][rod.type_id];
                        let dist_factor =
                            1.0 - (dist - rod_repel_rad) / (INTERACTION_RADIUS - rod_repel_rad);
                        total_force += dir * force_strength * dist_factor.max(0.0);
                    }
                }
            }

            velocity_a.0 += total_force * FORCE_FACTOR;
            velocity_a.0 *= 1.0 - (FRICTION * DT_MULTIPLIER);
        });
}

fn integrate_rods(
    rules: Res<SimulationRules>,
    grid: Res<SpatialGrid>,
    mut query: Query<(&mut Transform, &Rod, &mut Velocity)>,
) {
    let row_count = grid.rows as i32;
    let col_count = grid.cols as i32;

    for (mut transform, rod, mut velocity) in query.iter_mut() {
        let pos_rod = transform.translation.xy();
        let mut total_force = Vec2::ZERO;
        let half_len = ROD_LENGTH / 2.0;
        let (sin, cos) = rod.angle.sin_cos();
        let dir_vec = Vec2::new(cos, sin);
        let start = pos_rod - dir_vec * half_len;
        let end = pos_rod + dir_vec * half_len;

        // Rods are large, so we scan a 3x3 area around the rod's center
        // A more robust solution would rasterize the line, but for this length, 3x3 is usually enough
        let x = (pos_rod.x + WORLD_WIDTH / 2.0).clamp(0.0, WORLD_WIDTH - 0.1);
        let y = (pos_rod.y + WORLD_HEIGHT / 2.0).clamp(0.0, WORLD_HEIGHT - 0.1);
        let center_col = (x / CELL_SIZE) as i32;
        let center_row = (y / CELL_SIZE) as i32;

        let search_range = 2;

        for dy in -search_range..=search_range {
            for dx in -search_range..=search_range {
                let mut r = center_row + dy;
                let mut c = center_col + dx;
                if r < 0 {
                    r = row_count - 1;
                } else if r >= row_count {
                    r = 0;
                }
                if c < 0 {
                    c = col_count - 1;
                } else if c >= col_count {
                    c = 0;
                }
                let cell_idx = (r * col_count + c) as usize;

                // === TRAVERSE LINKED LIST ===
                let mut other_idx = grid.head[cell_idx];
                while other_idx != -1 {
                    let idx = other_idx as usize;
                    let particle_data = grid.particles[idx];
                    other_idx = grid.next[idx]; // Advance

                    let mut p_pos = particle_data.pos;
                    let mut delta = p_pos - pos_rod;
                    if delta.x > WORLD_WIDTH * 0.5 {
                        delta.x -= WORLD_WIDTH;
                        p_pos.x -= WORLD_WIDTH;
                    } else if delta.x < -WORLD_WIDTH * 0.5 {
                        delta.x += WORLD_WIDTH;
                        p_pos.x += WORLD_WIDTH;
                    }
                    if delta.y > WORLD_HEIGHT * 0.5 {
                        delta.y -= WORLD_HEIGHT;
                        p_pos.y -= WORLD_HEIGHT;
                    } else if delta.y < -WORLD_HEIGHT * 0.5 {
                        delta.y += WORLD_HEIGHT;
                        p_pos.y += WORLD_HEIGHT;
                    }

                    let closest = closest_point_on_segment(p_pos, start, end);
                    delta = p_pos - closest;
                    let dist_sq = delta.length_squared();

                    if dist_sq > 0.001 && dist_sq < INTERACTION_RADIUS * INTERACTION_RADIUS {
                        let dist = dist_sq.sqrt();
                        let dir = delta / dist;
                        let rod_repel_rad = ROD_WIDTH + 2.0;
                        let mut force_mag = 0.0;
                        if dist < rod_repel_rad {
                            force_mag = -5.0 * (1.0 - dist / rod_repel_rad);
                        } else {
                            let force_strength =
                                rules.attraction_matrix[rod.type_id][particle_data.type_id];
                            let dist_factor =
                                1.0 - (dist - rod_repel_rad) / (INTERACTION_RADIUS - rod_repel_rad);
                            force_mag = force_strength * dist_factor.max(0.0);
                        }
                        total_force += dir * force_mag;
                    }
                }
            }
        }

        velocity.0 += total_force * (FORCE_FACTOR * 0.5);
        velocity.0 *= 1.0 - (FRICTION * DT_MULTIPLIER);

        transform.translation.x += velocity.0.x * DT_MULTIPLIER;
        transform.translation.y += velocity.0.y * DT_MULTIPLIER;

        let half_w = WORLD_WIDTH / 2.0;
        let half_h = WORLD_HEIGHT / 2.0;
        if transform.translation.x > half_w {
            transform.translation.x -= WORLD_WIDTH;
        } else if transform.translation.x < -half_w {
            transform.translation.x += WORLD_WIDTH;
        }
        if transform.translation.y > half_h {
            transform.translation.y -= WORLD_HEIGHT;
        } else if transform.translation.y < -half_h {
            transform.translation.y += WORLD_HEIGHT;
        }
    }
}

fn handle_wrapping(mut query: Query<(&mut Transform, &Velocity), With<Particle>>) {
    let half_w = WORLD_WIDTH / 2.0;
    let half_h = WORLD_HEIGHT / 2.0;
    for (mut transform, velocity) in query.iter_mut() {
        transform.translation.x += velocity.0.x * DT_MULTIPLIER;
        transform.translation.y += velocity.0.y * DT_MULTIPLIER;
        if transform.translation.x > half_w {
            transform.translation.x -= WORLD_WIDTH;
        } else if transform.translation.x < -half_w {
            transform.translation.x += WORLD_WIDTH;
        }
        if transform.translation.y > half_h {
            transform.translation.y -= WORLD_HEIGHT;
        } else if transform.translation.y < -half_h {
            transform.translation.y += WORLD_HEIGHT;
        }
    }
}

fn handle_camera_zoom(
    mut query: Query<&mut OrthographicProjection, With<MainCamera>>,
    mut scroll_evr: EventReader<bevy::input::mouse::MouseWheel>,
) {
    for ev in scroll_evr.read() {
        for mut projection in query.iter_mut() {
            let scale_change = 1.0 - ev.y * 0.1;
            projection.scale *= scale_change;
            projection.scale = projection.scale.clamp(0.1, 5.0);
        }
    }
}

fn handle_camera_pan(
    mut query: Query<(&mut Transform, &OrthographicProjection), With<MainCamera>>,
    buttons: Res<ButtonInput<MouseButton>>,
    mut motion_evr: EventReader<MouseMotion>,
) {
    if !buttons.pressed(MouseButton::Left) {
        return;
    }
    let mut pan = Vec2::ZERO;
    for ev in motion_evr.read() {
        pan += ev.delta;
    }
    for (mut transform, projection) in query.iter_mut() {
        transform.translation.x -= pan.x * projection.scale;
        transform.translation.y += pan.y * projection.scale;
    }
}
