use std::collections::VecDeque;

const REST_EPS: f32 = 0.001;
const TRACK_SPEED: f32 = 1.85;
const TRACK_DRAG_SCALE: f32 = 1.020;
const TRACK_CLICK_SCALE: f32 = 1.020;
const TRACK_PULSE: f32 = 0.040;
const TRACK_SHIFT: f32 = 4.0;
const DROP_SPEED: f32 = 1.35;
const FADE_SPEED: f32 = 1.55;
const DAMP_SCALE: f32 = 1.25;
const TRAIL_DELAY: f32 = 0.032;
const LIFT_WIDTH: f32 = 0.11;
const VOLUME_EXP: f32 = 0.84;
const EDGE_SQUEEZE: f32 = 0.30;

#[derive(Clone)]
pub(super) struct Motion {
    pub(super) committed: usize,
    pub(super) left: f32,
    pub(super) right: f32,
    pub(super) y: f32,
    pub(super) h_scale: f32,
    pub(super) track_scale: f32,
    pub(super) track_shift_x: f32,
    pub(super) dragging: bool,
    v_left: f32,
    v_right: f32,
    vy: f32,
    v_height: f32,
    v_scale: f32,
    v_shift: f32,
    lift: f32,
    v_lift: f32,
    flight: f32,
    flight_peak: f32,
    trail_delay: f32,
    track_pulse: f32,
    direction: f32,
    slot_w: f32,
    count: usize,
    grabbed: bool,
    grab_center: f32,
    moved: bool,
    down: [f32; 2],
    ptr_x: f32,
    prev_x: f32,
    ptr_v: f32,
    drag_y: f32,
    history: VecDeque<(f64, f32)>,
    resting: bool,
}

impl Motion {
    pub(super) fn new(current: usize, slot_w: f32) -> Self {
        let slot_w = slot_w.max(0.5);
        Self {
            committed: current,
            slot_w,
            count: current + 1,
            left: current as f32 * slot_w,
            right: (current + 1) as f32 * slot_w,
            y: 0.0,
            h_scale: 1.0,
            track_scale: 1.0,
            track_shift_x: 0.0,
            v_left: 0.0,
            v_right: 0.0,
            vy: 0.0,
            v_height: 0.0,
            v_scale: 0.0,
            v_shift: 0.0,
            lift: 0.0,
            v_lift: 0.0,
            flight: 0.0,
            flight_peak: 0.0,
            trail_delay: 0.0,
            track_pulse: 0.0,
            direction: 0.0,
            dragging: false,
            grabbed: false,
            grab_center: 0.0,
            moved: false,
            down: [0.0; 2],
            ptr_x: 0.0,
            prev_x: 0.0,
            ptr_v: 0.0,
            drag_y: 0.0,
            history: VecDeque::new(),
            resting: true,
        }
    }

    pub(super) fn sync(&mut self, current: usize, slot_w: f32, count: usize) {
        self.count = count.max(1);
        let slot_w = slot_w.max(0.5);
        if self.slot_w != slot_w {
            let ratio = slot_w / self.slot_w;
            self.slot_w = slot_w;
            for x in [
                &mut self.left,
                &mut self.right,
                &mut self.v_left,
                &mut self.v_right,
                &mut self.ptr_x,
                &mut self.prev_x,
                &mut self.ptr_v,
                &mut self.grab_center,
            ] {
                *x *= ratio;
            }
            for (_, x) in &mut self.history {
                *x *= ratio;
            }
        }
        if !self.dragging && self.committed != current {
            self.jump(current, false);
        }
    }

    fn center(&self, index: usize) -> f32 {
        (index as f32 + 0.5) * self.slot_w
    }

    fn slot_at(&self, x: f32) -> usize {
        ((x / self.slot_w).floor() as usize).min(self.count - 1)
    }

    pub(super) fn jump(&mut self, index: usize, keyboard: bool) {
        let index = index.min(self.count - 1);
        if index == self.committed {
            return;
        }
        if keyboard {
            self.cancel();
        }
        let distance = self.center(index) - (self.left + self.right) * 0.5;
        let slots = distance.abs() / self.slot_w;
        self.direction = distance.signum();
        let in_flight = self.flight > 0.15 || self.trail_delay > 0.0;
        self.trail_delay = if keyboard && in_flight {
            0.0
        } else {
            TRAIL_DELAY
        };
        self.track_pulse = TRACK_PULSE;
        self.flight_peak = (0.92 + slots * 0.04).min(1.0);
        let kick = self.direction * (195.0 + slots * 82.0);
        if self.direction > 0.0 {
            self.v_right += kick;
        } else {
            self.v_left += kick;
        }
        self.committed = index;
        self.resting = false;
    }

    pub(super) fn press(&mut self, x: f32, screen: [f32; 2], time: f64, count: usize) {
        self.count = count.max(1);
        self.dragging = true;
        self.grab_center = (self.left + self.right) * 0.5;
        self.grabbed = (x - self.grab_center).abs() <= self.slot_w * 0.55;
        self.moved = false;
        self.down = screen;
        self.prev_x = x;
        self.ptr_x = x;
        self.ptr_v = 0.0;
        self.drag_y = 0.0;
        self.history.clear();
        self.record(x, time);
        self.resting = false;
        if self.grabbed {
            self.track_pulse = TRACK_PULSE;
            self.v_height += 1.35;
        } else {
            self.jump(self.slot_at(x), false);
        }
    }

    pub(super) fn pointer(&mut self, x: f32, screen: [f32; 2], time: f64, count: usize) {
        if !self.dragging {
            return;
        }
        self.count = count.max(1);
        let dy = screen[1] - self.down[1];
        if !self.moved && (screen[0] - self.down[0]).hypot(dy) > 5.0 {
            self.moved = true;
            self.grabbed = true;
            self.trail_delay = 0.0;
        }
        self.ptr_x = x;
        self.drag_y = 10.0 * dy / (dy.abs() + 26.0);
        self.record(x, time);
    }

    fn record(&mut self, x: f32, time: f64) {
        if self.history.back().is_some_and(|&(t, _)| t == time) {
            self.history.pop_back();
        }
        self.history.push_back((time, x));
        while self.history.get(1).is_some_and(|&(t, _)| t <= time - 0.070) {
            self.history.pop_front();
        }
    }

    pub(super) fn release(&mut self, time: f64, count: usize) {
        if !self.dragging {
            return;
        }
        self.count = count.max(1);
        if self.moved {
            self.record(self.ptr_x, time);
            let mut speed = 0.0;
            if let (Some(&(t, x)), Some(&(next_t, next_x))) =
                (self.history.front(), self.history.get(1))
            {
                // Interpolate the first sample at the window boundary at low frame rates.
                let start = t.max(time - 0.070);
                let start_x = x + (next_x - x) * ((start - t) / (next_t - t)) as f32;
                speed = ((self.ptr_x - start_x) / ((time - start) as f32).max(0.004))
                    .clamp(-2200.0, 2200.0);
            }
            let projected = self.ptr_x + (speed / 1000.0) * 0.991 / (1.0 - 0.991);
            self.committed = self.slot_at(projected);
            self.direction =
                (self.center(self.committed) - (self.left + self.right) * 0.5).signum();
            let (front, back) = if speed >= 0.0 {
                (&mut self.v_right, &mut self.v_left)
            } else {
                (&mut self.v_left, &mut self.v_right)
            };
            let sim_speed = speed / DROP_SPEED;
            *front += 0.78 * sim_speed;
            *back += 1.15 * sim_speed;
            self.flight_peak = self.lift.max((speed.abs() / 650.0).min(1.0));
        }
        self.cancel();
    }

    pub(super) fn cancel(&mut self) {
        self.dragging = false;
        self.grabbed = false;
        self.moved = false;
        self.history.clear();
    }

    pub(super) fn energy(&self) -> f32 {
        self.lift.max(self.flight).clamp(0.0, 1.0)
    }

    pub(super) fn settled(&self) -> bool {
        self.resting && !self.dragging
    }

    pub(super) fn snap(&mut self) {
        self.left = self.committed as f32 * self.slot_w;
        self.right = (self.committed + 1) as f32 * self.slot_w;
        self.y = 0.0;
        self.h_scale = 1.0;
        self.track_scale = 1.0;
        self.track_shift_x = 0.0;
        self.v_left = 0.0;
        self.v_right = 0.0;
        self.vy = 0.0;
        self.v_height = 0.0;
        self.v_scale = 0.0;
        self.v_shift = 0.0;
        self.lift = 0.0;
        self.v_lift = 0.0;
        self.flight = 0.0;
        self.flight_peak = 0.0;
        self.trail_delay = 0.0;
        self.track_pulse = 0.0;
        self.resting = true;
    }

    pub(super) fn step(&mut self, dt: f32) {
        if self.settled() {
            return;
        }
        self.resting = false;
        let dt = dt.clamp(0.001, 0.033);
        if self.dragging && self.moved {
            let raw = ((self.ptr_x - self.prev_x) / dt.max(0.004)).clamp(-2200.0, 2200.0);
            let prev = self.ptr_v;
            self.ptr_v += (raw - prev) * (1.0 - (-20.0 * dt).exp());
            let drop = prev.abs() - self.ptr_v.abs();
            let reversed = prev * self.ptr_v < -2200.0;
            if drop > 18.0 || reversed {
                let impulse = ((drop / 8.0).clamp(0.0, 110.0) + if reversed { 46.0 } else { 0.0 })
                    / DROP_SPEED;
                self.v_left += impulse;
                self.v_right -= impulse;
                self.v_height += ((drop / 620.0).clamp(0.0, 1.65)
                    + if reversed { 0.55 } else { 0.0 })
                    / DROP_SPEED.sqrt();
            }
        }
        self.prev_x = self.ptr_x;
        // The nonlinear cohesion force gets stiff near the width limits.
        let max_speed = DROP_SPEED.max(TRACK_SPEED).max(FADE_SPEED);
        let steps = (dt * max_speed * 240.0).ceil() as u32;
        for _ in 0..steps {
            self.advance(dt / steps as f32);
        }
        if !self.dragging
            && self.trail_delay == 0.0
            && self.track_pulse == 0.0
            && self.energy() <= 0.004
            && [
                self.left - self.committed as f32 * self.slot_w,
                self.right - (self.committed + 1) as f32 * self.slot_w,
                self.y,
                self.h_scale - 1.0,
                self.track_scale - 1.0,
                self.track_shift_x,
                self.v_left,
                self.v_right,
                self.vy,
                self.v_height,
                self.v_scale,
                self.v_shift,
                self.v_lift,
            ]
            .iter()
            .all(|e| e.abs() <= REST_EPS)
        {
            self.snap();
        }
    }

    fn advance(&mut self, real_dt: f32) {
        let drop_dt = real_dt * DROP_SPEED;
        let track_dt = real_dt * TRACK_SPEED;
        let fade_dt = real_dt * FADE_SPEED;

        let following = self.dragging && self.moved;
        let x = if following {
            self.ptr_x
        } else if self.grabbed {
            self.grab_center
        } else {
            self.center(self.committed)
        };
        let over = x - x.clamp(self.center(0), self.center(self.count - 1));
        let center = (self.left + self.right) * 0.5;
        let arrival = ((x - center).abs() / (self.slot_w * 0.58)).min(1.0);
        let speed = ((self.v_left + self.v_right).abs() * 0.5 / 130.0).min(1.0);
        self.trail_delay = (self.trail_delay - real_dt).max(0.0);
        if !self.dragging && self.trail_delay == 0.0 {
            self.flight_peak *= (-4.0 * fade_dt).exp();
        }
        let flight_goal = self.flight_peak * arrival.max(speed);
        let rate = if flight_goal > self.flight { 22.0 } else { 6.8 };
        self.flight += (flight_goal - self.flight) * (1.0 - (-rate * fade_dt).exp());
        let held = self.dragging && self.grabbed;
        spring(
            &mut self.lift,
            &mut self.v_lift,
            f32::from(held),
            if held {
                (205.0, 14.5 * DAMP_SCALE)
            } else {
                (145.0, 14.0 * DAMP_SCALE)
            },
            fade_dt,
        );
        self.lift = self.lift.clamp(0.0, 1.18);
        self.track_pulse = (self.track_pulse - real_dt).max(0.0);
        let scale = if self.dragging {
            TRACK_DRAG_SCALE
        } else if self.track_pulse > 0.0 {
            TRACK_CLICK_SCALE
        } else {
            1.0
        };
        // Critically damp the backplate so its edges and labels return without oscillating.
        let scale_stiffness: f32 = if self.dragging { 210.0 } else { 145.0 };
        spring(
            &mut self.track_scale,
            &mut self.v_scale,
            scale,
            (scale_stiffness, 2.0 * scale_stiffness.sqrt()),
            track_dt,
        );
        self.track_scale = self.track_scale.clamp(0.98, 1.08);
        let shift_stiffness: f32 = if following { 220.0 } else { 140.0 };
        spring(
            &mut self.track_shift_x,
            &mut self.v_shift,
            TRACK_SHIFT * over / (over.abs() + 55.0),
            (shift_stiffness, 2.0 * shift_stiffness.sqrt()),
            track_dt,
        );

        let active_w = self.slot_w * (1.0 + LIFT_WIDTH * self.lift.max(self.flight));
        let desired_w = active_w - (self.slot_w * EDGE_SQUEEZE) * over.abs() / (over.abs() + 62.0);
        let edge = x - over + 20.0 * over / (over.abs() + 50.0);
        let target_left = edge - active_w * 0.5
            + if over > 0.0 {
                active_w - desired_w
            } else {
                0.0
            };
        let target_right = target_left + desired_w;
        let dir = if following {
            x - center
        } else {
            self.direction
        };
        let trailing_error = if dir >= 0.0 {
            target_left - self.left
        } else {
            target_right - self.right
        };
        let (front, back) = if following {
            if dir.abs() > 2.0 {
                ((350.0, 26.5), (170.0, 13.5))
            } else {
                ((195.0, 12.2), (195.0, 12.2))
            }
        } else if self.trail_delay > 0.0 {
            ((305.0, 22.0), (62.0, 11.0))
        } else if trailing_error.abs() > self.slot_w * 0.20 {
            ((225.0, 18.5), (220.0, 12.2))
        } else {
            ((185.0, 11.6), (185.0, 11.6))
        };
        let (l, r) = if dir >= 0.0 {
            (back, front)
        } else {
            (front, back)
        };
        let w_err = self.right - self.left - desired_w;
        let stretch = (w_err - self.slot_w * 0.18).max(0.0);
        let compress = (-w_err - self.slot_w * 0.16).max(0.0);
        let tension = (28.0 + stretch * stretch * 1.45 + compress * compress * 1.20) * w_err
            + (3.8 + (stretch + compress) * 0.35) * DAMP_SCALE * (self.v_right - self.v_left);
        self.v_left +=
            (l.0 * (target_left - self.left) - l.1 * DAMP_SCALE * self.v_left + tension) * drop_dt;
        self.v_right +=
            (r.0 * (target_right - self.right) - r.1 * DAMP_SCALE * self.v_right - tension)
                * drop_dt;
        self.left += self.v_left * drop_dt;
        self.right += self.v_right * drop_dt;
        let live_w = self.right - self.left;
        let width = live_w.clamp(self.slot_w * 0.66, active_w * 1.46);
        if width != live_w {
            self.left += (live_w - width) * 0.5;
            self.right = self.left + width;
            self.v_left = (self.v_left + self.v_right) * 0.5;
            self.v_right = self.v_left;
        }
        spring(
            &mut self.y,
            &mut self.vy,
            if following { self.drag_y } else { 0.0 },
            if following {
                (280.0, 22.0 * DAMP_SCALE)
            } else {
                (165.0, 12.0 * DAMP_SCALE)
            },
            drop_dt,
        );
        let volume_h = (active_w / width).powf(VOLUME_EXP);
        let height =
            (volume_h * (1.0 + 0.16 * self.y.abs() / (self.y.abs() + 16.0))).clamp(0.78, 1.34);
        spring(
            &mut self.h_scale,
            &mut self.v_height,
            height,
            (175.0, 10.6 * DAMP_SCALE),
            drop_dt,
        );
        self.h_scale = self.h_scale.clamp(0.75, 1.36);
        if !self.dragging && self.energy() < REST_EPS {
            // At larger x, a substep below one f32 ULP cannot finish moving an edge.
            // Snap only its sub-millipoint residual; its spring velocity still decays.
            for (p, i) in [
                (&mut self.left, self.committed),
                (&mut self.right, self.committed + 1),
            ] {
                let target = i as f32 * self.slot_w;
                if (*p - target).abs() <= REST_EPS {
                    *p = target;
                }
            }
        }
    }
}

fn spring(p: &mut f32, v: &mut f32, target: f32, (k, d): (f32, f32), dt: f32) {
    *v += (k * (target - *p) - d * *v) * dt;
    *p += *v * dt;
}
