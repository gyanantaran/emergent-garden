use bevy::input::mouse::MouseMotion;
use bevy::prelude::*;
use bevy::sprite::{MaterialMesh2dBundle, Mesh2dHandle};
use rand::Rng;

// --- Constants ---
const PARTICLE_COUNT: usize = 8000;
const ROD_COUNT: usize = 1000;
const TYPES_COUNT: usize = 6;
const WORLD_WIDTH: f32 = 3000.0;
const WORLD_HEIGHT: f32 = 1500.0;
const INTERACTION_RADIUS: f32 = 50.0;
const CELL_SIZE: f32 = INTERACTION_RADIUS;
const FORCE_FACTOR: f32 = 10.0;
const TORQUE_FACTOR: f32 = 0.05;
const DT_MULTIPLIER: f32 = 0.02;
const REPULSION_RADIUS: f32 = 12.0;
const ROD_LENGTH: f32 = 10.0;
const ROD_WIDTH: f32 = 1.0;

// --- QUADRANT FRICTIONS ---
// 0.0 = No Friction (Ice/Space), 1.0 = Instant Stop (Glue)
const FRICTION_TOP_RIGHT: f32 = 2.0; // "Space"
const FRICTION_TOP_LEFT: f32 = 3.0; // "Ice"
const FRICTION_BOT_LEFT: f32 = 3.5; // "Water"
const FRICTION_BOT_RIGHT: f32 = 4.0; // "Tar/Mud"

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Emergent Garden - 4 Quadrants".into(),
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
        .add_systems(Startup, (setup, setup_quadrant_lines)) // Added visual lines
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
    angular_velocity: f32,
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

// --- OPTIMIZED GRID ---
#[derive(Resource)]
struct SpatialGrid {
    head: Vec<i32>,
    next: Vec<i32>,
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
            next: vec![-1; PARTICLE_COUNT],
            particles: Vec::with_capacity(PARTICLE_COUNT),
            cols,
            rows,
        }
    }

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

// --- Helper Functions ---

// Calculates friction based on world position
fn get_local_friction(pos: Vec2) -> f32 {
    if pos.x >= 0.0 {
        if pos.y >= 0.0 {
            FRICTION_TOP_RIGHT
        } else {
            FRICTION_BOT_RIGHT
        }
    } else {
        if pos.y >= 0.0 {
            FRICTION_TOP_LEFT
        } else {
            FRICTION_BOT_LEFT
        }
    }
}

fn closest_point_on_segment(p: Vec2, a: Vec2, b: Vec2) -> Vec2 {
    let ab = b - a;
    let t = (p - a).dot(ab) / ab.length_squared().max(0.0001);
    a + ab * t.clamp(0.0, 1.0)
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
            Rod {
                type_id,
                angle,
                angular_velocity: 0.0,
            },
            Velocity(Vec2::ZERO),
        ));
    }
}

// Draws white lines to show the quadrants
fn setup_quadrant_lines(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    let line_mesh = meshes.add(Rectangle::new(WORLD_WIDTH, 2.0)).into();
    let mat = materials.add(Color::WHITE.with_alpha(0.2));

    // Horizontal Line
    commands.spawn(MaterialMesh2dBundle {
        mesh: line_mesh,
        material: mat.clone(),
        transform: Transform::from_xyz(0.0, 0.0, -5.0),
        ..default()
    });

    // Vertical Line
    let vert_mesh = meshes.add(Rectangle::new(2.0, WORLD_HEIGHT)).into();
    commands.spawn(MaterialMesh2dBundle {
        mesh: vert_mesh,
        material: mat,
        transform: Transform::from_xyz(0.0, 0.0, -5.0),
        ..default()
    });
}

fn prepare_spatial_acceleration(
    mut grid: ResMut<SpatialGrid>,
    query: Query<(&Transform, &Particle)>,
) {
    grid.clear();
    for (transform, particle) in query.iter() {
        grid.particles.push(ParticleData {
            pos: transform.translation.xy(),
            type_id: particle.type_id,
        });
    }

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
            next[index] = head[cell_idx];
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

            // 1. PARTICLE INTERACTIONS
            let x = (pos_a.x + WORLD_WIDTH / 2.0).clamp(0.0, WORLD_WIDTH - 0.1);
            let y = (pos_a.y + WORLD_HEIGHT / 2.0).clamp(0.0, WORLD_HEIGHT - 0.1);
            let center_col = (x / CELL_SIZE) as i32;
            let center_row = (y / CELL_SIZE) as i32;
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

                    let mut other_idx = grid.head[cell_idx];
                    while other_idx != -1 {
                        let idx = other_idx as usize;
                        let other_particle = grid.particles[idx];
                        other_idx = grid.next[idx];

                        let mut delta = other_particle.pos - pos_a;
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

            // 2. ROD INTERACTIONS
            for rod in rod_data {
                let mut rod_pos = rod.pos;
                let mut delta_center = rod_pos - pos_a;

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

            // APPLY FORCE
            velocity_a.0 += total_force * FORCE_FACTOR;

            // --- APPLY VARIABLE FRICTION ---
            let friction = get_local_friction(pos_a);
            velocity_a.0 *= 1.0 - (friction * DT_MULTIPLIER);
        });
}

fn integrate_rods(
    rules: Res<SimulationRules>,
    grid: Res<SpatialGrid>,
    mut query: Query<(&mut Transform, &mut Rod, &mut Velocity)>,
) {
    let row_count = grid.rows as i32;
    let col_count = grid.cols as i32;

    for (mut transform, mut rod, mut velocity) in query.iter_mut() {
        let pos_rod = transform.translation.xy();
        let mut total_force = Vec2::ZERO;
        let mut total_torque = 0.0;

        let half_len = ROD_LENGTH / 2.0;
        let (sin, cos) = rod.angle.sin_cos();
        let dir_vec = Vec2::new(cos, sin);
        let start = pos_rod - dir_vec * half_len;
        let end = pos_rod + dir_vec * half_len;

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

                let mut other_idx = grid.head[cell_idx];
                while other_idx != -1 {
                    let idx = other_idx as usize;
                    let particle_data = grid.particles[idx];
                    other_idx = grid.next[idx];

                    let mut p_pos = particle_data.pos;
                    let mut delta_wrap = p_pos - pos_rod;
                    if delta_wrap.x > WORLD_WIDTH * 0.5 {
                        delta_wrap.x -= WORLD_WIDTH;
                        p_pos.x -= WORLD_WIDTH;
                    } else if delta_wrap.x < -WORLD_WIDTH * 0.5 {
                        delta_wrap.x += WORLD_WIDTH;
                        p_pos.x += WORLD_WIDTH;
                    }
                    if delta_wrap.y > WORLD_HEIGHT * 0.5 {
                        delta_wrap.y -= WORLD_HEIGHT;
                        p_pos.y -= WORLD_HEIGHT;
                    } else if delta_wrap.y < -WORLD_HEIGHT * 0.5 {
                        delta_wrap.y += WORLD_HEIGHT;
                        p_pos.y += WORLD_HEIGHT;
                    }

                    let closest = closest_point_on_segment(p_pos, start, end);
                    let delta = p_pos - closest;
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

                        let force_vec = dir * force_mag;
                        total_force += force_vec;
                        let lever_arm = closest - pos_rod;
                        let torque = lever_arm.x * force_vec.y - lever_arm.y * force_vec.x;
                        total_torque += torque;
                    }
                }
            }
        }

        // APPLY FORCES
        velocity.0 += total_force * (FORCE_FACTOR * 0.5);
        rod.angular_velocity += total_torque * TORQUE_FACTOR;

        // --- APPLY VARIABLE FRICTION ---
        let friction = get_local_friction(pos_rod);

        velocity.0 *= 1.0 - (friction * DT_MULTIPLIER);
        rod.angular_velocity *= 1.0 - (friction * DT_MULTIPLIER);

        // UPDATE TRANSFORMS
        transform.translation.x += velocity.0.x * DT_MULTIPLIER;
        transform.translation.y += velocity.0.y * DT_MULTIPLIER;
        rod.angle += rod.angular_velocity * DT_MULTIPLIER;
        transform.rotation = Quat::from_rotation_z(rod.angle);

        // WRAPPING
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
