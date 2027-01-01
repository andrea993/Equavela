# The Dirac impulses of a function: the curve of a plot trace, and the list `impulses`.

"""
What `δ_ℝ` was asked for while a curve is evaluated. `arguments` holds the argument of each call in
order (`duals` the same with their automatic derivative), `differentiated` whether the call was
inside a numeric derivative. Every `δ_ℝ` is 0 but the call number `active`, which has the value
`height`.
"""
mutable struct _ImpulseRecorder
    arguments::Vector{Any}
    duals::Vector{Any}
    differentiated::Vector{Bool}
    derivative::Bool
    active::Int
    height::Float64
end
_ImpulseRecorder() = _ImpulseRecorder(Any[], Any[], Bool[], false, 0, 0.0)

const _IMPULSES = ScopedValue{Union{Nothing,_ImpulseRecorder}}(nothing)

"The value of `δ_ℝ(t)` while a recorder is active."
function _record_impulse(recorder::_ImpulseRecorder, t)
    push!(recorder.arguments, _undifferentiated(t))
    push!(recorder.duals, t)
    push!(recorder.differentiated, recorder.derivative)
    length(recorder.arguments) == recorder.active ? recorder.height / oneunit(float(real(t))) :
    zero(1 / oneunit(float(real(t))))
end

_undifferentiated(t) = t
_undifferentiated(t::ForwardDiff.Dual) = _undifferentiated(ForwardDiff.value(t))

"`f(x)` with the impulse `active` at `height` and the others at 0, and the arguments of its `δ_ℝ`."
function _with_impulses(f, recorder, x, active=0, height=0.0)
    empty!(recorder.arguments)
    empty!(recorder.duals)
    empty!(recorder.differentiated)
    recorder.active, recorder.height = active, height
    f(x)
end

"""
    eq_plot_curve(f, range)

`f` at each value of a range variable, as `eq_map_range` gives it. When the curve has Dirac
impulses inside the range, the result is the column of two matrices `[curve; impulses]`: `curve`
with every `δ_ℝ` at 0, and one row `(position, weight)` per impulse. The position counts the values
of the range from 0 and has a fraction between two of them.

A term `w(x)·δ_ℝ(g(x))` has an impulse of weight `w(x₀)/|g′(x₀)|` at each simple root `x₀` of `g`.
The weight is the change of `f(x₀)` when that `δ_ℝ` goes from 0 to 1.
"""
function eq_plot_curve(f, range::EqRange)
    recorder = _ImpulseRecorder()
    with(_IMPULSES => recorder) do
        arguments = Vector{Vector{Any}}()
        values = Any[]
        for x in range
            push!(values, _with_impulses(f, recorder, x))
            push!(arguments, isempty(recorder.arguments) ? _NO_ARGUMENTS : copy(recorder.arguments))
        end
        curve = narrow(reshape(values, :, 1))
        all(isempty, arguments) && return curve
        all(value -> value isa Number, values) || return curve
        at(position) = range.start + position * range.step
        found = _curve_impulses(f, recorder, at, arguments, "a plot")
        all(impulse -> iszero(imag(impulse.second)), found) ||
            eqerror("a plot needs a real weight for a Dirac impulse δ_ℝ")
        isempty(found) && return curve
        impulses = Float64[real(impulse[column]) for impulse in found, column in 1:2]
        reshape(Any[curve, impulses], :, 1)
    end
end

const _NO_ARGUMENTS = Any[]

"""
The impulses `position => weight` of `f`, in increasing position. `at(position)` is the value of
the variable, `arguments` holds the arguments of the `δ_ℝ` at the positions 0, 1, 2, …, and the
weights are in base units. `what` names the caller in an error.
"""
function _curve_impulses(f, recorder, at, arguments, what)
    found = Pair{Float64,ComplexF64}[]
    for j in eachindex(arguments), k in eachindex(arguments[j])
        here = _impulse_bare(arguments[j][k])
        position = if iszero(here)
            Float64(j - 1)
        elseif j < length(arguments) && length(arguments[j+1]) == length(arguments[j]) &&
               here * _impulse_bare(arguments[j+1][k]) < 0
            _impulse_position(f, recorder, at, k, j - 1, here, _impulse_bare(arguments[j+1][k]))
        end
        position === nothing && continue
        position = _polished_position(f, recorder, at, k, position)
        weight = _impulse_weight(f, recorder, at, k, position, what)
        iszero(weight) && continue
        # Two impulses at one point are one, whatever way the expression writes them.
        same = findfirst(impulse -> abs(impulse.first - position) < 1e-9, found)
        if same === nothing
            push!(found, position => weight)
        else
            found[same] = found[same].first => found[same].second + weight
        end
    end
    filter!(impulse -> !iszero(impulse.second), found)
    sort!(found; by=first)
end

"The argument of the impulse `k` at a position of the range; `nothing` when `f` does not reach it."
function _impulse_argument(f, recorder, at, k, position)
    _with_impulses(f, recorder, at(position))
    k <= length(recorder.arguments) ? _impulse_bare(recorder.arguments[k]) : nothing
end

"""
The root of the argument of the impulse `k` between two values of the range, where it changes sign
from `low` to `high`, by bisection from the root of the straight line between them. `nothing` when
the argument jumps over 0.
"""
function _impulse_position(f, recorder, at, k, first, low, high)
    scale = abs(high - low)
    a, b = 0.0, 1.0
    s = low / (low - high)
    for _ in 1:60
        value = _impulse_argument(f, recorder, at, k, first + s)
        value === nothing && return nothing
        abs(value) <= 1e-12 * scale && return first + s
        value * low > 0 ? (a = s) : (b = s)
        s = (a + b) / 2
    end
    value = _impulse_argument(f, recorder, at, k, first + s)
    value !== nothing && abs(value) <= 1e-9 * scale ? first + s : nothing
end

"The weight of the impulse `k` at `position`, the root of its argument."
function _impulse_weight(f, recorder, at, k, position, what)
    x = at(position)
    base = _with_impulses(f, recorder, x)
    recorder.differentiated[k] &&
        eqerror("$what cannot show the derivative of a Dirac impulse δ_ℝ")
    change(height) = ustrip(upreferred(_with_impulses(f, recorder, x, k, height) - base))
    weight = change(1.0)
    isapprox(change(2.0), 2 * weight; rtol=1e-9, atol=1e-12) ||
        eqerror("$what shows only the impulses δ_ℝ that are multiplied by a value")
    slope = _impulse_slope(f, recorder, at, k, position)
    abs(slope) > 1e-9 || eqerror("δ_ℝ has no weight where its argument only touches 0")
    ComplexF64(weight) / abs(slope)
end

"The derivative of the argument of the impulse `k` with respect to the variable, in base units."
function _impulse_slope(f, recorder, at, k, position)
    x = at(position)
    exact = try
        _with_impulses(f, recorder, ForwardDiff.Dual{_ImpulseRecorder}(_impulse_bare(x), 1.0) * upreferred(unit(x)))
        k <= length(recorder.duals) ? _dual_slope(recorder.duals[k]) : nothing
    catch error
        _ad_failure(error) || rethrow()
        nothing
    end
    exact !== nothing && isfinite(exact) && return exact
    # A difference of fourth order: exact for an argument up to the fourth degree.
    step = 1 / 8
    values = [_impulse_argument(f, recorder, at, k, position + n * step) for n in (-2, -1, 1, 2)]
    any(isnothing, values) && return 0.0
    (values[1] - 8 * values[2] + 8 * values[3] - values[4]) / (12 * step) /
    _impulse_bare(at(1.0) - at(0.0))
end

_dual_slope(t::Unitful.AbstractQuantity) = _dual_slope(ustrip(upreferred(t)))
_dual_slope(t::Complex) = _dual_slope(real(t))
_dual_slope(t::ForwardDiff.Dual{_ImpulseRecorder}) = Float64(ForwardDiff.partials(t, 1))
_dual_slope(t) = nothing

"The position of the impulse `k` after a Newton step, when that brings its argument closer to 0."
function _polished_position(f, recorder, at, k, position)
    here = _impulse_argument(f, recorder, at, k, position)
    (here === nothing || iszero(here)) && return position
    slope = _impulse_slope(f, recorder, at, k, position) * _impulse_bare(at(1.0) - at(0.0))
    abs(slope) > 0 || return position
    next = position - here / slope
    abs(next - position) < 1e-6 || return position
    there = _impulse_argument(f, recorder, at, k, next)
    there !== nothing && abs(there) < abs(here) ? next : position
end

# The steps between the limits of `impulses`.
const _IMPULSE_STEPS = 1000

"""
    eq_impulses(f, a, b)

The Dirac impulses of `f` between `a` and `b`, limits included: one row `(position, weight)` per
impulse, in increasing position, and no rows without impulses. The weight of `w(x)·δ_ℝ(g(x))` is
`w(x₀)/|g′(x₀)|` at a root `x₀` of `g`; it has the unit of `f` times that of `x`.
"""
function eq_impulses(f, a, b)
    f isa Function || eqerror("impulses needs the name of a function of one variable")
    a, b = eqnum(a), eqnum(b)
    for limit in (a, b)
        limit isa Number && isfinite(limit) && iszero(imag(limit)) ||
            eqerror("impulses needs finite real limits")
    end
    a, b = float(real(a)), float(real(b))
    unit(a) == unit(b) || (b = try
        uconvert(unit(a), b)
    catch error
        error isa Unitful.DimensionError && eqerror("impulses: the limits must have the same units")
        rethrow()
    end)
    a == b && eqerror("impulses needs two different limits")
    a > b && ((a, b) = (b, a))
    step = (b - a) / _IMPULSE_STEPS
    at(position) = position == _IMPULSE_STEPS ? b : a + position * step
    recorder = _ImpulseRecorder()
    with(_IMPULSES => recorder) do
        arguments = Vector{Vector{Any}}()
        value = nothing
        for position in 0:_IMPULSE_STEPS
            value = _with_impulses(f, recorder, at(position))
            value isa Number || eqerror("impulses needs a function that gives a number")
            push!(arguments, isempty(recorder.arguments) ? _NO_ARGUMENTS : copy(recorder.arguments))
        end
        found = _curve_impulses(f, recorder, at, arguments, "impulses")
        weight_unit = upreferred(unit(value) * unit(a))
        real_weights = all(impulse -> iszero(imag(impulse.second)), found)
        rows = Matrix{Any}(undef, length(found), 2)
        for (row, (position, weight)) in enumerate(found)
            rows[row, 1] = at(position)
            rows[row, 2] = (real_weights ? real(weight) : weight) * weight_unit
        end
        narrow(rows)
    end
end
eq_impulses(args...) =
    eqerror("impulses takes a function and two limits, got $(length(args)) arguments")
