//! Crabby Calculator core: expression engine, keypad state
//! machine with history tape and memory register, unit
//! conversion, programmer-mode integer math, and a semantic
//! agent API with permissions and audit.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a tabbed calculator window on the shared Crabby UI engine
//! (foundation/platform/render/text/ui path crates).
//!
//! Also: graphing (expressions in x), statistics, date
//! arithmetic and loan maths (`analysis`), gamma-based
//! factorial for non-integers, exact number theory
//! (Pollard-rho factorisation, totient/Mobius/divisor
//! functions, Lehmer prime counting), more distributions,
//! one-way ANOVA and a quadratic solver. Leap-4 adds exact
//! and bounded numerics (`numeric`): interval arithmetic
//! with directed-rounding bounds, exact rationals, complex
//! arithmetic, small matrices, polynomial regression and
//! safeguarded root finding. Leap-5 adds applied
//! numerics: QR/Cholesky/symmetric-eigen factorisations,
//! polynomial real-root isolation, interpolation,
//! optimisation, and FFT convolution.
//!
//! Honest limits: there is no currency conversion (no live
//! rates without a network service), and the agent API is a
//! library facade, not a network endpoint.

pub mod agent;
pub mod analysis;
pub mod calc;
pub mod convert;
pub mod engine;
pub mod graph;
pub mod numeric;
pub mod persist;
pub mod strings;
pub use crabby_suite_ui::png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, Health};
pub use analysis::{
    best_rational, chi_square_cdf, chi_square_goodness_of_fit, continued_fraction, exponential_cdf,
    f_cdf, geometric_cdf, geometric_pmf, hypergeometric_cdf, hypergeometric_pmf, lognormal_cdf,
    mean_confidence_interval, negative_binomial_cdf, negative_binomial_pmf, nth_weekday_of_month,
    one_sample_t_test, one_way_anova, quadratic_roots, root_mean_square, student_t_cdf,
    student_t_inverse_cdf, weibull_cdf, welch_t_test, western_easter, Anova, QuadraticRoots, TTest,
    MAX_DISTRIBUTION_N,
};
pub use calc::{Calculator, HistoryEntry, Key};
pub use convert::{
    best_unit, convert_all, convert_named, feet_inches_to_metres, format_int,
    metres_to_feet_inches, parse_int, parse_quantity, Base, BitOp, Category, Unit, WordSize,
    CATEGORIES,
};
pub use engine::{
    evaluate, evaluate_with_x, format_number, gamma, is_multi_arg_function, prime_factorization,
    prime_pi, AngleMode, CalcError, MAX_PRIMEPI_N,
};
pub use graph::{
    analysis_summary, arc_length, average_value, derivative, find_extrema, find_inflections,
    find_intersections, find_roots, integrate, intersection_summary, sample_series, sample_visible,
    second_derivative, tangent_line, trace_selected, value_table, Extremum, ExtremumKind,
    GraphFunction, GraphState, Intersection, Sample, MAX_GRAPH_FUNCTIONS, MAX_GRAPH_SAMPLES,
    MAX_TABLE_ROWS,
};
pub use numeric::{
    barycentric_weights, bisect_root, brent_maximize, brent_minimize, convolution, dft, fft,
    golden_maximize, golden_minimize, illinois_root, interpolate_barycentric, interpolate_newton,
    newton_coefficients, newton_root_bracketed, poly_add, poly_compose, poly_derivative,
    poly_divmod, poly_eval, poly_integral, poly_mul, poly_real_roots, polynomial_regression,
    simpson_integral, trapezoid_integral, Complex, CubicSpline, EigenDecomposition, Interval,
    LeastSquares, Matrix, Optimum, PolyFit, Quadrature, Rational, RootResult, MAX_FFT_LEN,
    MAX_INTERPOLATION_POINTS, MAX_MATRIX_DIM, MAX_POLY_DEGREE, MAX_REGRESSION_DEGREE,
};
pub use persist::{
    deserialize_into, deserialize_with_graph_into, load_into, load_with_graph_into,
    save as save_store, save_with_graph, serialize as serialize_store, serialize_with_graph,
    MAX_GRAPH_EXPRESSION, MAX_GRAPH_RANGE, MAX_HISTORY_EXPRESSION, MAX_STORE_BYTES,
    MIN_GRAPH_RANGE,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use strings::Lang;

/// Wall-clock Unix seconds for audit entries.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
