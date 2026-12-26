//! Stops a call that takes too long or holds too much (enterprise #288).
//!
//! [`limited`] runs a call within its query's limits. Every loop in this crate that can grow with
//! the size of a value, and most of all with its square, calls [`tick`]: once the work should
//! stop, it unwinds to [`limited`], which then has no value. So no loop hands half a result to the
//! code around it. The unwinding is not a panic: no hook runs and nothing is printed.
//!
//! The loops of the `geo` crate know nothing of this. `geo` computes with any number type, so they
//! run on [`Ticking`] where they are long: an `f64` that ticks when it is compared, which every
//! such loop does all the time.

use crate::cancel;
use geo::kernels::{Kernel, RobustKernel};
use geo::validation::InvalidGeometry;
use geo::{Coord, CoordsIter, GeoNum, Geometry, MapCoords, Orientation, Validation};
use i_overlay::watch::{GoOn, Watch};
use num_traits::{Bounded, Float, FromPrimitive, Num, NumCast, One, Signed, ToPrimitive, Zero};
use std::cell::Cell;
use std::cmp::Ordering;
use std::num::FpCategory;
use std::ops::{Add, Div, Mul, Neg, Rem, Sub};
use std::sync::Arc;
use std::sync::atomic::{self, AtomicBool};

/// What unwinds out of a stopped call.
struct Stop;

thread_local! {
    /// Whether [`limited`] is there to catch a [`Stop`].
    static CAUGHT: Cell<bool> = const { Cell::new(false) };
    /// How many more [`tick`]s before the next one asks.
    static LEFT: Cell<u32> = const { Cell::new(0) };
}

/// The value of `f`, which stops with `control`: then `None`.
pub fn limited<R>(control: cancel::Control, f: impl FnOnce() -> R) -> Option<R> {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAUGHT.with(|c| c.set(self.0));
        }
    }
    i_overlay::watch::set(|| Watch { look, shared });
    let _restore = Restore(CAUGHT.with(|c| c.replace(true)));
    // What `f` leaves behind is what it keeps between calls: whole or not there.
    let run = std::panic::AssertUnwindSafe(|| cancel::scope(Some(control), f));
    match std::panic::catch_unwind(run) {
        Ok(value) => Some(value),
        Err(e) if e.is::<Stop>() => None,
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// The value of `f`, or `None` when it needs more memory than the call has left: then there may be
/// another way. The call still stops for its other reasons.
pub(crate) fn within_room<R>(f: impl FnOnce() -> R) -> Option<R> {
    let Some(outer) = cancel::current().filter(|_| CAUGHT.with(Cell::get)) else {
        return Some(f());
    };
    let control = cancel::Control::new(Arc::new(move || outer.says_stop()))
        .with_budget(cancel::Budget::new(cancel::room()));
    let value = limited(control, f);
    if value.is_none() {
        tick_now();
    }
    value
}

/// What the library behind `geo`'s overlays calls in its loops.
fn look(work: usize, bytes: usize) {
    tick_over(work);
    if bytes > 0 && CAUGHT.with(Cell::get) {
        fits(bytes);
    }
}

/// [`look`] for its other threads, which don't leave the call: this one does.
fn shared() -> Option<GoOn> {
    if !CAUGHT.with(Cell::get) {
        return None;
    }
    let control = cancel::current()?;
    Some(Arc::new(move |bytes| control.may_hold(bytes)))
}

/// The limits of a query for the calls made for it outside the evaluator, on any thread: each
/// call may hold as much as the query may.
#[derive(Clone, Default)]
pub struct Limits {
    check: Option<cancel::Check>,
    memory: Option<usize>,
    over: Arc<AtomicBool>,
}

impl Limits {
    /// Calls stop once `check` says so, or when one needs more than `memory` bytes.
    pub fn new(check: Option<cancel::Check>, memory: Option<usize>) -> Self {
        Self {
            check,
            memory,
            over: Arc::default(),
        }
    }

    /// Whether a call needed more than the memory: its query fails.
    pub fn over_memory(&self) -> bool {
        self.over.load(atomic::Ordering::Relaxed)
    }

    /// The value of `f`, or `None` when it was stopped, or an earlier call for its memory.
    pub fn run<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        if self.over_memory() {
            return None;
        }
        let check = self.check.clone().unwrap_or_else(|| Arc::new(|| false));
        let control = cancel::Control::new(check);
        let Some(memory) = self.memory else {
            return limited(control, f);
        };
        let budget = cancel::Budget::new(memory);
        let value = limited(control.with_budget(Arc::clone(&budget)), f);
        if budget.is_over() {
            self.over.store(true, atomic::Ordering::Relaxed);
            return None;
        }
        value
    }
}

#[cold]
fn stop() {
    if CAUGHT.with(Cell::get) {
        std::panic::resume_unwind(Box::new(Stop));
    }
}

/// Stops the call when it should: for inner loops, as [`cancel::stopped`], with one look at a
/// counter.
#[inline]
pub(crate) fn tick() {
    let left = LEFT.with(Cell::get);
    if left == 0 {
        ask();
    } else {
        LEFT.with(|c| c.set(left - 1));
    }
}

#[cold]
#[inline(never)]
fn ask() {
    LEFT.with(|c| c.set(1023));
    tick_now();
}

/// [`tick`] that asks at once: for loops with long turns.
pub(crate) fn tick_now() {
    if cancel::stopped_now() {
        stop();
    }
}

/// [`tick`] before looking through `n` things without one.
#[inline]
pub(crate) fn tick_over(n: usize) {
    if n < 1 << 12 {
        tick();
    } else {
        tick_now();
    }
}

/// Stops the call when `list`, which grows, does not fit in its memory.
#[inline]
pub(crate) fn grows<T>(list: &[T]) {
    if list.len().is_multiple_of(1 << 12) && !list.is_empty() {
        // A list that is full is copied to twice its size.
        fits(3 * std::mem::size_of_val(list));
    }
}

/// Stops the call when it may not hold `bytes` for a while.
pub(crate) fn fits(bytes: usize) {
    if !cancel::fits(bytes) {
        stop();
    }
}

/// `g` with numbers that stop.
#[must_use]
pub(crate) fn ticking(g: &Geometry<f64>) -> Geometry<Ticking> {
    g.map_coords(ticking_coord)
}

pub(crate) fn ticking_coord(c: Coord<f64>) -> Coord<Ticking> {
    Coord {
        x: Ticking(c.x),
        y: Ticking(c.y),
    }
}

/// So few coordinates need no [`ticking`].
const SMALL: usize = 1 << 11;

/// Whether `g` is valid.
#[expect(clippy::disallowed_methods, reason = "small or ticking")]
pub(crate) fn is_valid(g: &Geometry<f64>) -> bool {
    if g.coords_count() <= SMALL {
        g.is_valid()
    } else {
        ticking(g).is_valid()
    }
}

/// What is wrong with `g`.
#[expect(clippy::disallowed_methods, reason = "small or ticking")]
pub(crate) fn validation_errors(g: &Geometry<f64>) -> Vec<InvalidGeometry> {
    if g.coords_count() <= SMALL {
        g.validation_errors()
    } else {
        ticking(g).validation_errors()
    }
}

/// An `f64` that asks whether to stop when it is compared.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ticking(pub(crate) f64);

impl From<f32> for Ticking {
    fn from(v: f32) -> Self {
        Self(v.into())
    }
}

impl From<Ticking> for f64 {
    fn from(v: Ticking) -> Self {
        v.0
    }
}

impl PartialEq for Ticking {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        tick();
        self.0 == other.0
    }
}

impl PartialOrd for Ticking {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        tick();
        self.0.partial_cmp(&other.0)
    }
    #[inline]
    fn lt(&self, other: &Self) -> bool {
        tick();
        self.0 < other.0
    }
    #[inline]
    fn le(&self, other: &Self) -> bool {
        tick();
        self.0 <= other.0
    }
    #[inline]
    fn gt(&self, other: &Self) -> bool {
        tick();
        self.0 > other.0
    }
    #[inline]
    fn ge(&self, other: &Self) -> bool {
        tick();
        self.0 >= other.0
    }
}

impl GeoNum for Ticking {
    type Ker = TickingKernel;

    #[inline]
    fn total_cmp(&self, other: &Self) -> Ordering {
        tick();
        self.0.total_cmp(&other.0)
    }
}

/// `geo`'s kernel for `f64`.
#[derive(Default, Debug)]
pub(crate) struct TickingKernel;

pub(crate) fn plain(c: Coord<Ticking>) -> Coord<f64> {
    Coord { x: c.x.0, y: c.y.0 }
}

impl Kernel<Ticking> for TickingKernel {
    #[inline]
    fn orient2d(p: Coord<Ticking>, q: Coord<Ticking>, r: Coord<Ticking>) -> Orientation {
        tick();
        RobustKernel::orient2d(plain(p), plain(q), plain(r))
    }

    #[inline]
    fn dot_product_sign(u: Coord<Ticking>, v: Coord<Ticking>) -> Orientation {
        tick();
        RobustKernel::dot_product_sign(plain(u), plain(v))
    }
}

macro_rules! operators {
    ($($trait:ident $method:ident),*) => {$(
        impl $trait for Ticking {
            type Output = Self;
            #[inline]
            fn $method(self, other: Self) -> Self {
                Self($trait::$method(self.0, other.0))
            }
        }
    )*};
}
operators!(Add add, Sub sub, Mul mul, Div div, Rem rem);

impl Neg for Ticking {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self(-self.0)
    }
}

impl std::iter::Sum for Ticking {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        Self(iter.map(|n| n.0).sum())
    }
}

impl Zero for Ticking {
    fn zero() -> Self {
        Self(0.0)
    }
    fn is_zero(&self) -> bool {
        self.0 == 0.0
    }
}

impl One for Ticking {
    fn one() -> Self {
        Self(1.0)
    }
}

impl Num for Ticking {
    type FromStrRadixErr = <f64 as Num>::FromStrRadixErr;
    fn from_str_radix(text: &str, radix: u32) -> Result<Self, Self::FromStrRadixErr> {
        f64::from_str_radix(text, radix).map(Self)
    }
}

impl ToPrimitive for Ticking {
    fn to_i64(&self) -> Option<i64> {
        self.0.to_i64()
    }
    fn to_u64(&self) -> Option<u64> {
        self.0.to_u64()
    }
    fn to_f64(&self) -> Option<f64> {
        Some(self.0)
    }
}

impl NumCast for Ticking {
    fn from<T: ToPrimitive>(n: T) -> Option<Self> {
        n.to_f64().map(Self)
    }
}

impl FromPrimitive for Ticking {
    fn from_i64(n: i64) -> Option<Self> {
        f64::from_i64(n).map(Self)
    }
    fn from_u64(n: u64) -> Option<Self> {
        f64::from_u64(n).map(Self)
    }
    fn from_f64(n: f64) -> Option<Self> {
        Some(Self(n))
    }
}

impl Bounded for Ticking {
    fn min_value() -> Self {
        Self(f64::MIN)
    }
    fn max_value() -> Self {
        Self(f64::MAX)
    }
}

impl Signed for Ticking {
    fn abs(&self) -> Self {
        Self(self.0.abs())
    }
    fn abs_sub(&self, other: &Self) -> Self {
        Self((self.0 - other.0).max(0.0))
    }
    fn signum(&self) -> Self {
        Self(Signed::signum(&self.0))
    }
    fn is_positive(&self) -> bool {
        Signed::is_positive(&self.0)
    }
    fn is_negative(&self) -> bool {
        Signed::is_negative(&self.0)
    }
}

impl float_next_after::NextAfter for Ticking {
    fn next_after(self, other: Self) -> Self {
        Self(self.0.next_after(other.0))
    }
}

impl Float for Ticking {
    fn nan() -> Self {
        Self(<f64 as Float>::nan())
    }
    fn infinity() -> Self {
        Self(<f64 as Float>::infinity())
    }
    fn neg_infinity() -> Self {
        Self(<f64 as Float>::neg_infinity())
    }
    fn neg_zero() -> Self {
        Self(<f64 as Float>::neg_zero())
    }
    fn min_value() -> Self {
        Self(<f64 as Float>::min_value())
    }
    fn min_positive_value() -> Self {
        Self(<f64 as Float>::min_positive_value())
    }
    fn epsilon() -> Self {
        Self(<f64 as Float>::epsilon())
    }
    fn max_value() -> Self {
        Self(<f64 as Float>::max_value())
    }
    fn is_nan(self) -> bool {
        Float::is_nan(self.0)
    }
    fn is_infinite(self) -> bool {
        Float::is_infinite(self.0)
    }
    fn is_finite(self) -> bool {
        Float::is_finite(self.0)
    }
    fn is_normal(self) -> bool {
        Float::is_normal(self.0)
    }
    fn is_subnormal(self) -> bool {
        Float::is_subnormal(self.0)
    }
    fn classify(self) -> FpCategory {
        Float::classify(self.0)
    }
    fn floor(self) -> Self {
        Self(Float::floor(self.0))
    }
    fn ceil(self) -> Self {
        Self(Float::ceil(self.0))
    }
    fn round(self) -> Self {
        Self(Float::round(self.0))
    }
    fn trunc(self) -> Self {
        Self(Float::trunc(self.0))
    }
    fn fract(self) -> Self {
        Self(Float::fract(self.0))
    }
    fn abs(self) -> Self {
        Self(Float::abs(self.0))
    }
    fn signum(self) -> Self {
        Self(Float::signum(self.0))
    }
    fn is_sign_positive(self) -> bool {
        Float::is_sign_positive(self.0)
    }
    fn is_sign_negative(self) -> bool {
        Float::is_sign_negative(self.0)
    }
    fn mul_add(self, a: Self, b: Self) -> Self {
        Self(Float::mul_add(self.0, a.0, b.0))
    }
    fn recip(self) -> Self {
        Self(Float::recip(self.0))
    }
    fn powi(self, n: i32) -> Self {
        Self(Float::powi(self.0, n))
    }
    fn powf(self, n: Self) -> Self {
        Self(Float::powf(self.0, n.0))
    }
    fn sqrt(self) -> Self {
        tick();
        Self(Float::sqrt(self.0))
    }
    fn exp(self) -> Self {
        Self(Float::exp(self.0))
    }
    fn exp2(self) -> Self {
        Self(Float::exp2(self.0))
    }
    fn ln(self) -> Self {
        Self(Float::ln(self.0))
    }
    fn log(self, base: Self) -> Self {
        Self(Float::log(self.0, base.0))
    }
    fn log2(self) -> Self {
        Self(Float::log2(self.0))
    }
    fn log10(self) -> Self {
        Self(Float::log10(self.0))
    }
    fn to_degrees(self) -> Self {
        Self(Float::to_degrees(self.0))
    }
    fn to_radians(self) -> Self {
        Self(Float::to_radians(self.0))
    }
    fn max(self, other: Self) -> Self {
        tick();
        Self(Float::max(self.0, other.0))
    }
    fn min(self, other: Self) -> Self {
        tick();
        Self(Float::min(self.0, other.0))
    }
    fn clamp(self, min: Self, max: Self) -> Self {
        Self(Float::clamp(self.0, min.0, max.0))
    }
    fn abs_sub(self, other: Self) -> Self {
        Self((self.0 - other.0).max(0.0))
    }
    fn cbrt(self) -> Self {
        Self(Float::cbrt(self.0))
    }
    fn hypot(self, other: Self) -> Self {
        tick();
        Self(Float::hypot(self.0, other.0))
    }
    fn sin(self) -> Self {
        Self(Float::sin(self.0))
    }
    fn cos(self) -> Self {
        Self(Float::cos(self.0))
    }
    fn tan(self) -> Self {
        Self(Float::tan(self.0))
    }
    fn asin(self) -> Self {
        Self(Float::asin(self.0))
    }
    fn acos(self) -> Self {
        Self(Float::acos(self.0))
    }
    fn atan(self) -> Self {
        Self(Float::atan(self.0))
    }
    fn atan2(self, other: Self) -> Self {
        Self(Float::atan2(self.0, other.0))
    }
    fn sin_cos(self) -> (Self, Self) {
        {
            let (a, b) = Float::sin_cos(self.0);
            (Self(a), Self(b))
        }
    }
    fn exp_m1(self) -> Self {
        Self(Float::exp_m1(self.0))
    }
    fn ln_1p(self) -> Self {
        Self(Float::ln_1p(self.0))
    }
    fn sinh(self) -> Self {
        Self(Float::sinh(self.0))
    }
    fn cosh(self) -> Self {
        Self(Float::cosh(self.0))
    }
    fn tanh(self) -> Self {
        Self(Float::tanh(self.0))
    }
    fn asinh(self) -> Self {
        Self(Float::asinh(self.0))
    }
    fn acosh(self) -> Self {
        Self(Float::acosh(self.0))
    }
    fn atanh(self) -> Self {
        Self(Float::atanh(self.0))
    }
    fn integer_decode(self) -> (u64, i16, i8) {
        Float::integer_decode(self.0)
    }
    fn copysign(self, sign: Self) -> Self {
        Self(Float::copysign(self.0, sign.0))
    }
}
