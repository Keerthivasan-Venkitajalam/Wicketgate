//! What runs behind the live demo on the website.
//!
//! `gate` and `cost` are not copies. They are the files the proxy is built from, included by
//! path, so the decisions on the page are the ones the program makes. Everything around them
//! in `world` is a simulation: the site, the line in front of it, the people and the crawlers,
//! following `src/demo.rs`. Cookies are plain values here; the proxy signs them.

#[allow(dead_code)]
#[path = "../../../src/cost.rs"]
mod cost;
#[allow(dead_code)]
#[path = "../../../src/gate.rs"]
mod gate;
pub mod world;

use world::{Crowd, World};

/// A world and the numbers last read from it. JavaScript holds the pointer.
pub struct Stage {
    world: World,
    out: Vec<f32>,
}

fn stage<'a>(at: *mut Stage) -> &'a mut Stage {
    // SAFETY: the page only ever passes back what `create` returned, from one thread.
    unsafe { &mut *at }
}

#[unsafe(no_mangle)]
pub extern "C" fn create(seed: u32, protect: u32, crawlers_per_s: f32, patient_one_in: u32) -> *mut Stage {
    let crowd = Crowd { crawlers_per_s: f64::from(crawlers_per_s), patient_one_in: u64::from(patient_one_in), ..Crowd::default() };
    Box::into_raw(Box::new(Stage { world: World::after_a_look(u64::from(seed), protect != 0, crowd), out: Vec::new() }))
}

#[unsafe(no_mangle)]
pub extern "C" fn change(at: *mut Stage, crawlers_per_s: f32, patient_one_in: u32) {
    let w = &mut stage(at).world;
    w.crowd.crawlers_per_s = f64::from(crawlers_per_s);
    w.crowd.patient_one_in = u64::from(patient_one_in);
}

#[unsafe(no_mangle)]
pub extern "C" fn advance(at: *mut Stage, ms: u32) {
    stage(at).world.advance(u64::from(ms));
}

/// Everyone in the picture, five numbers each: id, who, where, place in line, and progress.
#[unsafe(no_mangle)]
pub extern "C" fn look(at: *mut Stage) -> *const f32 {
    let s = stage(at);
    s.out.clear();
    s.world.look(&mut s.out);
    s.out.as_ptr()
}

/// How many numbers `look` or `tally` left behind.
#[unsafe(no_mangle)]
pub extern "C" fn length(at: *mut Stage) -> u32 {
    stage(at).out.len() as u32
}

/// Seconds a typical page and one in twenty took lately, pages opened, given up on, waiting pages shown,
/// crawler requests, crawler pages, share of the time the site was busy, budget left.
#[unsafe(no_mangle)]
pub extern "C" fn tally(at: *mut Stage, recent_ms: u32) -> *const f32 {
    let s = stage(at);
    s.out.clear();
    s.world.tally(u64::from(recent_ms), &mut s.out);
    s.out.as_ptr()
}

/// One whole run of `wicketgate demo`: without the gate, a pause, and with it. Leaves the
/// numbers of `tally` twice.
#[unsafe(no_mangle)]
pub extern "C" fn trial(at: *mut Stage, seed: u32, seconds: u32, crawlers_per_s: f32, patient_one_in: u32) -> *const f32 {
    let crowd = Crowd { crawlers_per_s: f64::from(crawlers_per_s), patient_one_in: u64::from(patient_one_in), ..Crowd::default() };
    let s = stage(at);
    s.out.clear();
    world::demo(u64::from(seed), u64::from(seconds), crowd, &mut s.out);
    s.out.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn drop_stage(at: *mut Stage) {
    // SAFETY: as in `stage`, and the page forgets the pointer afterwards.
    drop(unsafe { Box::from_raw(stage(at)) });
}
