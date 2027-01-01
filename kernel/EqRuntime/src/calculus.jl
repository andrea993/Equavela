# Numeric calculus: the definite integral `∫[x ∈ a..b] f(x)` and the derivatives
# `ⅆ[x^n] f(x)`, `∂[x] f(x)` and `f′(x)`.
#
# Like `root`, the generator passes the expression as a lambda of the variable.
# `eq_integral(x -> f, a, b)`, `eq_derivative(x -> f, x0)` and
# `eq_derivative(x -> f, x0, n)`; `f′(x)` is `eq_derivative(f, x, 1)`.
#
# Choices where the spec is silent ().
# - Integral: adaptive Gauss-Kronrod (7, 15) with global bisection of the interval of
#   largest error estimate; the relative accuracy target is `max(TOL * 1e-6, 1e-14)`
#   (1e-9 for the default TOL = 0.001), with an absolute floor of `50 eps` times the
#   integral of |f|. A nested integral accepts the accuracy TOL once it has used 16
#   intervals. Infinite limits (`∞`, `-∞`) use the variable transforms
#   x = a + t/(1-t), x = b - t/(1-t) and x = t/(1-t^2); reversed limits negate. The
#   integrand may be a real or complex scalar, a matrix (integrated elementwise) or a
#   quantity.
# - Derivative: exact by automatic differentiation (nested ForwardDiff derivatives through
#   the expression); where the expression does not accept dual numbers, or when the region
#   asks for it, central differences of order n extrapolated to a zero step with
#   Richardson.jl, which also replace an exact value that is only rounding. Any non-negative integer order, real or complex scalars and matrices as
#   values.

const _GK_NODES = (
    0.991455371120812639206854697526329, 0.949107912342758524526189684047851,
    0.864864423359769072789712788640926, 0.741531185599394439863864773280788,
    0.586087235467691130294144838258730, 0.405845151377397166906606412076961,
    0.207784955007898467600689403773245, 0.0)
const _GK_WEIGHTS = (
    0.022935322010529224963732008058970, 0.063092092629978553290700663189204,
    0.104790010322250183839876322541518, 0.140653259715525918745189590510238,
    0.169004726639267902826583426598550, 0.190350578064785409913256402421014,
    0.204432940075298892414161999234649, 0.209482141084727828012999174891714)
# Gauss weights of the 7-point rule at the nodes 2, 4, 6 and 8 above.
const _G_WEIGHTS = (
    0.129484966168869693270611432679082, 0.279705391489276667901467771423780,
    0.381830050505118944950369775488975, 0.417959183673469387755102040816327)

const _QUAD_MAX_INTERVALS = 600
# Nested integrals: the interval is cut into this many parts before the bisection starts, and
# from this many intervals on the accuracy TOL is enough.
const _QUAD_NESTED_PARTS = 4
const _QUAD_NESTED_INTERVALS = 16

"""
An integral being calculated: `inner` when it is inside another one, `nested` when it is inside
another one or its integrand calculates one.
"""
mutable struct _QuadFrame
    const inner::Bool
    nested::Bool
end
const _QUAD_FRAME = ScopedValue{Union{Nothing,_QuadFrame}}(nothing)

"Relative accuracy target derived from TOL."
_calculus_rtol() = max(tol() * 1.0e-6, 1.0e-14)

"""
Wraps the user lambda: the variable is passed as a plain number times `xunit`, the result
is returned as a plain number or matrix in the unit of the first value; `yunit[]` holds
that unit (`nothing` for none, `missing` before the first call).
"""
function _calculus_eval(f, xunit, what)
    yunit = Ref{Any}(missing)
    function evaluate(t)
        value = eqnum(f(xunit === nothing ? t : t * xunit))
        if value isa AbstractMatrix
            all(element -> element isa Number && !(element isa Unitful.AbstractQuantity), value) ||
                eqerror("$what: arrays with units or non-numbers are not supported")
            value = float.(map(eqnum, value))
            plain_unit = nothing
        elseif value isa Unitful.AbstractQuantity
            plain_unit = unit(value)
        elseif value isa Number
            plain_unit = nothing
        else
            eqerror("$what: the expression must evaluate to a number or a matrix")
        end
        if yunit[] === missing
            yunit[] = plain_unit
        end
        if plain_unit === nothing
            yunit[] === nothing || eqerror("$what: the expression has inconsistent units")
        else
            yunit[] === nothing && eqerror("$what: the expression has inconsistent units")
            value = try
                ustrip(uconvert(yunit[], value))
            catch error
                error isa Unitful.DimensionError &&
                    eqerror("$what: the expression has inconsistent units")
                rethrow()
            end
        end
        value isa Number && (value = float(value))
        all(isfinite, value) || eqerror("$what: the expression is not finite at $(t)")
        value
    end
    evaluate, yunit
end

_with_unit(value, unit) = unit === nothing ? value : value * unit

# ----------------------------------------------------------------------------- integral

"One Gauss-Kronrod interval: (K15 estimate, error estimate, integral of |g|)."
function _gk15(g, a, b)
    center = (a + b) / 2
    half = (b - a) / 2
    fc = g(center)
    kronrod = _GK_WEIGHTS[8] * fc
    gauss = _G_WEIGHTS[4] * fc
    resabs = _GK_WEIGHTS[8] * norm(fc)
    for index in 1:7
        offset = half * _GK_NODES[index]
        f1 = g(center - offset)
        f2 = g(center + offset)
        pair = f1 + f2
        kronrod = kronrod + _GK_WEIGHTS[index] * pair
        iseven(index) && (gauss = gauss + _G_WEIGHTS[index ÷ 2] * pair)
        resabs += _GK_WEIGHTS[index] * (norm(f1) + norm(f2))
    end
    kronrod = kronrod * half
    (kronrod, norm(kronrod - gauss * half), resabs * abs(half))
end

"""
Adaptive quadrature of `g` over `[a, b]`. An integral inside another one, or holding one, is
nested: its cost multiplies, and a jump of the integrand would use up every interval at both
levels. It starts from several parts, so a narrow feature is not missed between the nodes, and
settles for the accuracy `TOL` when the full accuracy is not reached soon. That accuracy is
relative to the integral of `|g|`, so an integral that is zero by symmetry ends too.
"""
function _adaptive_integral(g, a, b)
    outer = _QUAD_FRAME[]
    outer === nothing || (outer.nested = true)
    frame = _QuadFrame(outer !== nothing, outer !== nothing)
    with(() -> _adaptive_integral(g, a, b, frame), _QUAD_FRAME => frame)
end

function _adaptive_integral(g, a, b, frame)
    rtol = _calculus_rtol()
    # (lo, hi, value, error estimate, integral of |g|)
    parts(n) = [(lo, hi, _gk15(g, lo, hi)...)
                for (lo, hi) in ((a + (b - a) * (k - 1) / n, a + (b - a) * k / n) for k in 1:n)]
    intervals = parts(frame.nested ? _QUAD_NESTED_PARTS : 1)
    # The first pass over the integrand may have found an integral in it.
    frame.nested && length(intervals) == 1 && (intervals = parts(_QUAD_NESTED_PARTS))
    total = sum(interval -> interval[3], intervals)
    total_error = sum(interval -> interval[4], intervals)
    total_abs = sum(interval -> interval[5], intervals)
    while total_error > max(rtol * norm(total), 50 * eps(Float64) * total_abs)
        if frame.nested && length(intervals) >= _QUAD_NESTED_INTERVALS &&
           total_error <= tol() * total_abs
            # An inner value smaller than its own error is noise around zero, which the outer
            # integral would try to resolve.
            return frame.inner && norm(total) <= total_error ? 0.0 * total : total
        end
        length(intervals) >= _QUAD_MAX_INTERVALS &&
            eqerror("integral did not converge; the integrand may be singular or oscillate too fast")
        worst = argmax([interval[4] for interval in intervals])
        lo, hi = intervals[worst][1], intervals[worst][2]
        middle = (lo + hi) / 2
        (middle == lo || middle == hi) &&
            eqerror("integral did not converge; the integrand may be singular")
        left = _gk15(g, lo, middle)
        right = _gk15(g, middle, hi)
        intervals[worst] = (lo, middle, left[1], left[2], left[3])
        push!(intervals, (middle, hi, right[1], right[2], right[3]))
        total = sum(interval -> interval[3], intervals)
        total_error = sum(interval -> interval[4], intervals)
        total_abs = sum(interval -> interval[5], intervals)
    end
    total
end

"""
    eq_integral(f, a, b)

The definite integral `∫[x ∈ a..b] f(x)`: adaptive Gauss-Kronrod quadrature
to a relative accuracy derived from `TOL`. Reversed limits negate the result, equal
limits give zero. `∞` (`Inf`) is allowed as either limit. Units: the variable carries
the unit of the limits, the result has the unit of `f` times that unit.
"""
function eq_integral(f, a, b)
    f isa Function || eqerror("integral needs an expression of the variable")
    # The impulses inside an integrand are not impulses of the curve a plot is evaluating.
    _IMPULSES[] === nothing || return with(() -> eq_integral(f, a, b), _IMPULSES => nothing)
    a, b = eqnum(a), eqnum(b)
    (a isa Number && b isa Number) || eqerror("integral needs numbers as limits")
    quantity(x) = x isa Unitful.AbstractQuantity
    xunit = nothing
    for bound in (a, b)
        if quantity(bound) && isfinite(ustrip(bound))
            xunit = unit(bound)
            break
        end
    end
    function plain(x)
        if quantity(x)
            xunit === nothing && return float(ustrip(x))   # an infinite quantity
            try
                return float(ustrip(uconvert(xunit, x)))
            catch error
                error isa Unitful.DimensionError &&
                    eqerror("integral: the limits must have the same units")
                rethrow()
            end
        end
        xunit === nothing || isinf(x) ||
            eqerror("integral: the limits must have the same units")
        x
    end
    lo, hi = plain(a), plain(b)
    for bound in (lo, hi)
        bound isa Complex && !iszero(imag(bound)) && eqerror("integral needs real limits")
        isnan(real(bound)) && eqerror("integral: a limit is NaN")
    end
    lo, hi = Float64(real(lo)), Float64(real(hi))
    evaluate, yunit = _calculus_eval(f, xunit, "integral")
    function finish(value)
        unit_y = yunit[] === missing ? nothing : yunit[]
        _with_unit(_with_unit(value, unit_y), xunit)
    end
    if lo == hi
        isinf(lo) && eqerror("integral: both limits are infinite")
        return finish(0.0 * evaluate(lo))
    end
    orient = 1.0
    if lo > hi
        lo, hi = hi, lo
        orient = -1.0
    end
    if isfinite(lo) && isfinite(hi)
        return finish(orient * _adaptive_integral(evaluate, lo, hi))
    elseif isfinite(lo)    # [lo, ∞): x = lo + t/(1-t), t in [0, 1)
        g = t -> evaluate(lo + t / (1 - t)) * (1 / (1 - t)^2)
        return finish(orient * _adaptive_integral(g, 0.0, 1.0))
    elseif isfinite(hi)    # (-∞, hi]: x = hi - t/(1-t)
        g = t -> evaluate(hi - t / (1 - t)) * (1 / (1 - t)^2)
        return finish(orient * _adaptive_integral(g, 0.0, 1.0))
    else                   # (-∞, ∞): x = t/(1-t^2), t in (-1, 1)
        g = t -> evaluate(t / (1 - t^2)) * ((1 + t^2) / (1 - t^2)^2)
        return finish(orient * _adaptive_integral(g, -1.0, 1.0))
    end
end

eq_integral(args...) =
    eqerror("integral takes an expression and two limits, got $(length(args)) arguments")

"""
    eq_impulse_integral(regular, a, b, impulses)

A definite integral whose integrand holds Dirac impulses: `regular` (or `nothing`) is
integrated numerically, and each impulse `(w, g)` stands for the term `w(x)·δ_ℝ(g(x))` with `g`
linear in `x`. It contributes `w(x₀)/|g′|` at the root `x₀` of `g` inside the limits, half of
it at a limit, nothing outside; reversed limits negate it.
"""
function eq_impulse_integral(regular, a, b, impulses)
    a, b = eqnum(a), eqnum(b)
    total = regular === nothing ? nothing : eq_integral(regular, a, b)
    orient = 1.0
    lo, hi = a, b
    if _impulse_bare(lo) > _impulse_bare(hi)
        lo, hi = hi, lo
        orient = -1.0
    end
    for (weight, argument) in impulses
        root, slope = _impulse_root(argument, lo, hi)
        root === nothing && continue
        at_limit = isapprox(_impulse_bare(root), _impulse_bare(lo); atol=1e-12) ||
                   isapprox(_impulse_bare(root), _impulse_bare(hi); atol=1e-12)
        inside = _impulse_bare(lo) < _impulse_bare(root) < _impulse_bare(hi)
        (inside || at_limit) || continue
        part = orient * (at_limit ? 0.5 : 1.0) * eqnum(weight(root)) / abs(slope)
        total = total === nothing ? part : total + part
    end
    total === nothing ? 0.0 : total
end

_impulse_bare(x) = Float64(real(x isa Unitful.AbstractQuantity ? ustrip(upreferred(x)) : x))

"The root of a linear impulse argument and its slope; `nothing` when the argument never vanishes."
function _impulse_root(argument, lo, hi)
    finite(x) = isfinite(_impulse_bare(x))
    one_step = finite(lo) ? (lo isa Unitful.AbstractQuantity ? oneunit(lo) : 1.0) :
               finite(hi) ? (hi isa Unitful.AbstractQuantity ? oneunit(hi) : 1.0) : 1.0
    x0 = finite(lo) ? lo : finite(hi) ? hi - one_step : zero(one_step)
    x1 = finite(hi) && hi != x0 ? hi : x0 + one_step
    g0, g1 = eqnum(argument(x0)), eqnum(argument(x1))
    slope = (g1 - g0) / (x1 - x0)
    middle = eqnum(argument((x0 + x1) / 2))
    scale = max(abs(_impulse_bare(g0)), abs(_impulse_bare(g1)), 1.0)
    isapprox(_impulse_bare(middle), _impulse_bare((g0 + g1) / 2); atol=1e-9 * scale) ||
        eqerror("δ_ℝ in an integral needs an argument linear in the variable")
    if iszero(_impulse_bare(slope))
        iszero(_impulse_bare(g0)) && eqerror("the Dirac delta δ_ℝ has no value at 0")
        return nothing, slope
    end
    return x0 - g0 / slope, slope
end

# --------------------------------------------------------------------------- derivative

# Every step of the finite differences is this fraction of the one before, at most this many steps.
const _DIFFERENCE_CONTRACTION = 0.6
const _DIFFERENCE_STEPS = 12
# The steps stop shrinking when the error estimate grows this much over the best one: the rest is rounding.
const _DIFFERENCE_GROWTH = 100

"""
    eq_derivative(f, x)
    eq_derivative(f, x, n)

Numeric `n`-th derivative (default 1, `n` a non-negative integer) of `f` at `x`. With
`derivatives = "auto"` (the default) it is exact, by automatic differentiation through `f`;
when `f` does not accept dual numbers, and with `derivatives = "finite-differences"`, it is
central differences of order `n` extrapolated to a zero step (Richardson.jl), to the
relative accuracy `tolerance` (by default from `TOL`). `f` is a function of one argument (a
lambda of the variable, or a worksheet function for `f′(x)`). The result has the unit of `f`
divided by the unit of `x` to the power `n`.
"""
function eq_derivative(f, x, order=1.0; derivatives=nothing, tolerance=nothing)
    f isa Function || eqerror("derivative needs a function of the variable")
    recorder = _IMPULSES[]
    if recorder !== nothing && !recorder.derivative
        recorder.derivative = true
        try
            return eq_derivative(f, x, order; derivatives, tolerance)
        finally
            recorder.derivative = false
        end
    end
    n = eqnum(order)
    (n isa Real && isinteger(n) && n >= 0) ||
        eqerror("the order of a derivative must be a non-negative integer")
    n = Int(n)
    x = eqnum(x)
    x isa Number || eqerror("derivative needs a number as the value of the variable")
    xunit = x isa Unitful.AbstractQuantity ? unit(x) : nothing
    x0 = xunit === nothing ? float(x) : float(ustrip(x))
    evaluate, yunit = _calculus_eval(f, xunit, "derivative")
    function finish(value)
        unit_y = yunit[] === missing ? nothing : yunit[]
        unit_total = if xunit === nothing || n == 0
            unit_y
        elseif unit_y === nothing
            inv(xunit^n)
        else
            unit_y / xunit^n
        end
        _with_unit(value, unit_total)
    end
    n == 0 && return finish(evaluate(x0))
    scale = iszero(x0) ? 1.0 : abs(x0)
    all_real = true
    function difference(step)
        total = sum((-1)^k * binomial(n, k) * evaluate(x0 + (n / 2 - k) * step) for k in 0:n)
        all_real &= eltype(total) <: Real
        # Complex throughout: a function can be real at one step and complex at the next.
        complex(total / step^n)
    end
    # The value and its error estimate, from a first step that is this fraction of `scale`. The
    # error of a central difference has only even powers of the step.
    function differences(fraction)
        value, error = extrapolate(difference, fraction * scale / n; power=2,
            contract=_DIFFERENCE_CONTRACTION,
            rtol=tolerance === nothing ? _calculus_rtol() : _derivative_tolerance(tolerance),
            breaktol=_DIFFERENCE_GROWTH, maxeval=_DIFFERENCE_STEPS)
        (all_real ? real(value) : value), error
    end
    if derivative_method(derivatives) === :auto
        exact = ad_derivative(evaluate, x0, n)
        exact === nothing || return finish(_without_rounding(evaluate, x0, n, exact, differences))
    end
    finish(first(differences(0.2)))
end

# The distance of the points that check a derivative, in units in the last place of `x`.
const _CHECK_DISTANCE = 3
# The relative change of a derivative between two such points that is taken as rounding.
const _CHECK_AGREEMENT = 1.0e-9

"""
The `n`-th derivative `exact` of `f` at `x`, found by automatic differentiation, unless rounding
dominates it: next to a removable pole the terms that should cancel leave only noise, which changes
from one floating-point number to the next. `differences(fraction)` then replaces it, when it is
clearly better.
"""
function _without_rounding(f, x, n, exact, differences)
    x isa Union{Float64,Float32} && !iszero(x) && eltype(exact) <: Union{AbstractFloat,Complex} ||
        return exact
    at(k) = ad_derivative(f, x + k * _CHECK_DISTANCE * eps(x), n)
    # `nothing` is a point where the derivative is not finite, such as the pole itself.
    distance(value) = value === nothing ? Inf : norm(value - exact)
    change = max(distance(at(1)), distance(at(-1)))
    change <= max(_CHECK_AGREEMENT * norm(exact), 1.0e-12 * norm(f(x)) / abs(x)^n) && return exact
    # A steep function or a corner changes linearly along each side; rounding does not.
    noise, spread = 0.0, 0.0
    for side in (1, -1)
        values = [at(side * k) for k in 1:4]
        for value in values
            value === nothing || (spread = max(spread, norm(value - exact)))
        end
        for k in 1:2
            any(isnothing, values[k:k+2]) && continue
            noise = max(noise, norm(values[k] - 2 * values[k+1] + values[k+2]))
        end
    end
    noise <= max(_CHECK_AGREEMENT * norm(exact), 0.1 * spread) && return exact
    (first_value, first_error), (second_value, second_error) = try
        differences(0.2), differences(0.13)
    catch error
        _ad_failure(error) || rethrow()
        return exact
    end
    doubt = max(first_error, second_error, norm(first_value - second_value))
    # Precise by themselves too: across a function that oscillates fast they only look better.
    size = max(norm(first_value), norm(f(x)) / abs(x)^n)
    better = doubt <= min(0.1 * noise, 1.0e-6 * size) && norm(first_value - exact) <= 10 * spread
    better ? (first_error <= second_error ? first_value : second_value) : exact
end

eq_derivative(args...) =
    eqerror("derivative takes a function, a point and optionally an order, got $(length(args)) arguments")

function _derivative_tolerance(value)
    v = eqnum(value)
    v isa Real && isfinite(v) && v > 0 || eqerror("the derivative tolerance must be a positive number")
    Float64(v)
end

"""`Jacob(F(x), x, [k])`: partial derivatives of a column-vector expression."""
function eq_jacob(f, x, k=nothing; derivatives=nothing, tolerance=nothing)
    f isa Function || eqerror("Jacob needs a vector function")
    x isa AbstractMatrix && size(x, 2) == 1 && !isempty(x) ||
        eqerror("Jacob: x must be a non-empty column vector")
    all(v -> v isa Number && isfinite(v), x) || eqerror("Jacob: x must contain finite numbers")
    count = k === nothing ? length(x) : eqnum(k)
    count isa Real && isinteger(count) && 1 <= count <= length(x) ||
        eqerror("Jacob: k must be an integer between 1 and the length of x")
    result = f(x)
    result isa AbstractMatrix && size(result, 2) == 1 && !isempty(result) ||
        eqerror("Jacob: the expression must be a non-empty column vector")
    rows = length(result)
    derivatives = [eq_derivative(t -> begin
        point = Matrix{Any}(x)
        point[j, 1] = t
        value = f(point)
        value isa AbstractMatrix && size(value) == (rows, 1) ||
            eqerror("Jacob: the expression must remain a column vector of the same size")
        value[i, 1]
    end, x[j, 1]; derivatives, tolerance) for i in 1:rows, j in 1:Int(count)]
    return derivatives
end
eq_jacob(args...) = eqerror("Jacob takes an expression, a vector and optionally a variable count")
