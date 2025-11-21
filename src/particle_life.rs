use bevy::input::mouse::MouseMotion; // Import needed for panning
use bevy::prelude::*;
use bevy::sprite::{MaterialMesh2dBundle, Mesh2dHandle};
use rand::Rng;

// --- Constants ---
const PARTICLE_COUNT: usize = 10000;
const TYPES_COUNT: usize = 6;
const WORLD_WIDTH: f32 = 8000.0;
const WORLD_HEIGHT: f32 = 4000.0;
const INTERACTION_RADIUS: f32 = 50.0;
const CELL_SIZE: f32 = 60.0;
const FORCE_FACTOR: f32 = 4.0;
const FRICTION: f32 = 0.4;
const DT_MULTIPLIER: f32 = 0.02;
const REPULSION_RADIUS: f32 = 15.0;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Emergent Garden - Pan & Zoom".into(),
                resolution: (1280.0, 900.0).into(),
                present_mode: bevy::window::PresentMode::AutoNoVsync,
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(Color::BLACK))
        .insert_resource(SimulationRules::random())
        .insert_resource(SpatialGrid::new())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                prepare_spatial_acceleration,
                simulation_step,
                handle_wrapping,
                handle_camera_zoom,
                handle_camera_pan, // <--- Added here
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
struct Velocity(Vec2);

#[derive(Component)]
struct MainCamera;

// --- Resources ---

#[derive(Clone, Copy)]
struct ParticleData {
    pos: Vec2,
    type_id: usize,
}

#[derive(Resource)]
struct SpatialGrid {
    cells: Vec<Vec<usize>>,
    particles: Vec<ParticleData>,
    cols: usize,
    rows: usize,
}

impl SpatialGrid {
    fn new() -> Self {
        let cols = (WORLD_WIDTH / CELL_SIZE).ceil() as usize;
        let rows = (WORLD_HEIGHT / CELL_SIZE).ceil() as usize;
        Self {
            cells: vec![vec![]; cols * rows],
            particles: Vec::with_capacity(PARTICLE_COUNT),
            cols,
            rows,
        }
    }

    fn clear(&mut self) {
        for cell in &mut self.cells {
            cell.clear();
        }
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
    let mesh_handle: Mesh2dHandle = meshes.add(Circle::new(2.5)).into();

    for _ in 0..PARTICLE_COUNT {
        let type_id = rng.gen_range(0..TYPES_COUNT);
        let x = rng.gen_range(-WORLD_WIDTH / 2.0..WORLD_WIDTH / 2.0);
        let y = rng.gen_range(-WORLD_HEIGHT / 2.0..WORLD_HEIGHT / 2.0);

        commands.spawn((
            MaterialMesh2dBundle {
                mesh: mesh_handle.clone(),
                material: materials.add(rules.colors[type_id]),
                transform: Transform::from_xyz(x, y, 0.0),
                ..default()
            },
            Particle { type_id },
            Velocity(Vec2::ZERO),
        ));
    }
}

fn prepare_spatial_acceleration(
    mut grid: ResMut<SpatialGrid>,
    query: Query<(&Transform, &Particle)>,
) {
    grid.clear();

    for (transform, particle) in query.iter() {
        let pos = transform.translation.xy();
        grid.particles.push(ParticleData {
            pos,
            type_id: particle.type_id,
        });
    }

    // Unbundle to satisfy borrow checker (The fix from previous step)
    let grid = grid.into_inner();
    let cols = grid.cols;
    let particles = &grid.particles;
    let cells = &mut grid.cells;

    for (index, p_data) in particles.iter().enumerate() {
        let x = (p_data.pos.x + WORLD_WIDTH / 2.0).clamp(0.0, WORLD_WIDTH - 0.1);
        let y = (p_data.pos.y + WORLD_HEIGHT / 2.0).clamp(0.0, WORLD_HEIGHT - 0.1);

        let col = (x / CELL_SIZE) as usize;
        let row = (y / CELL_SIZE) as usize;

        let cell_idx = row * cols + col;

        if cell_idx < cells.len() {
            cells[cell_idx].push(index);
        }
    }
}

fn simulation_step(
    rules: Res<SimulationRules>,
    grid: Res<SpatialGrid>,
    mut query: Query<(&Transform, &Particle, &mut Velocity)>,
) {
    query
        .par_iter_mut()
        .for_each(|(transform, particle_a, mut velocity_a)| {
            let pos_a = transform.translation.xy();
            // Inlined grid lookup
            let x = (pos_a.x + WORLD_WIDTH / 2.0).clamp(0.0, WORLD_WIDTH - 0.1);
            let y = (pos_a.y + WORLD_HEIGHT / 2.0).clamp(0.0, WORLD_HEIGHT - 0.1);
            let center_col = (x / CELL_SIZE) as i32;
            let center_row = (y / CELL_SIZE) as i32;

            let mut total_force = Vec2::ZERO;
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

                    let neighbor_cell_idx = (r * col_count + c) as usize;

                    for &other_idx in &grid.cells[neighbor_cell_idx] {
                        let other_particle = grid.particles[other_idx];

                        let mut delta = other_particle.pos - pos_a;

                        if delta.x > WORLD_WIDTH * 0.5 {
                            delta.x -= WORLD_WIDTH;
                        }
                        if delta.x < -WORLD_WIDTH * 0.5 {
                            delta.x += WORLD_WIDTH;
                        }
                        if delta.y > WORLD_HEIGHT * 0.5 {
                            delta.y -= WORLD_HEIGHT;
                        }
                        if delta.y < -WORLD_HEIGHT * 0.5 {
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
                                let dist_factor: f32 = 1.0
                                    - (dist - REPULSION_RADIUS)
                                        / (INTERACTION_RADIUS - REPULSION_RADIUS);
                                total_force += dir * force_strength * dist_factor.max(0.0);
                            }
                        }
                    }
                }
            }

            velocity_a.0 += total_force * FORCE_FACTOR;
            velocity_a.0 *= 1.0 - (FRICTION * DT_MULTIPLIER);
        });
}

fn handle_wrapping(mut query: Query<(&mut Transform, &Velocity), With<Particle>>) {
    let half_w = WORLD_WIDTH / 2.0;
    let half_h = WORLD_HEIGHT / 2.0;

    for (mut transform, velocity) in query.iter_mut() {
        transform.translation.x += velocity.0.x * DT_MULTIPLIER;
        transform.translation.y += velocity.0.y * DT_MULTIPLIER;

        if transform.translation.x > half_w {
            transform.translation.x -= WORLD_WIDTH;
        }
        if transform.translation.x < -half_w {
            transform.translation.x += WORLD_WIDTH;
        }
        if transform.translation.y > half_h {
            transform.translation.y -= WORLD_HEIGHT;
        }
        if transform.translation.y < -half_h {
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
            projection.scale = projection.scale.clamp(0.1, 15.0);
        }
    }
}

// === NEW SYSTEM FOR PANNING ===
fn handle_camera_pan(
    mut query: Query<(&mut Transform, &OrthographicProjection), With<MainCamera>>,
    buttons: Res<ButtonInput<MouseButton>>,
    mut motion_evr: EventReader<MouseMotion>,
) {
    // Only pan if Left Mouse Button is held
    if !buttons.pressed(MouseButton::Left) {
        return;
    }

    let mut pan = Vec2::ZERO;
    for ev in motion_evr.read() {
        pan += ev.delta;
    }

    for (mut transform, projection) in query.iter_mut() {
        // We invert X because dragging right moves the camera left (to see what's on the left)
        // We invert Y because dragging down (positive screen Y) should move camera up (positive world Y)
        transform.translation.x -= pan.x * projection.scale;
        transform.translation.y += pan.y * projection.scale;
    }
}
