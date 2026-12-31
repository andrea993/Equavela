# Interpolation and prediction: bspline, loess evaluation through
# interp, Spline2/Binterp/DWS, Bicubic2D, predict, polyint, polyiter, rationalint, Thiele.
# the reference application does not publish the algorithms behind these results; the conventions below are
# documented in the specification and marked where the help text is silent.

# ----------------------------------------------------------------- B-splines

"""
The values at `x` of the `deg + 1` B-splines of degree `deg` that are not zero on the knot interval
`span`, from the Cox-de Boor formula. With `w[i,p] = (x - t_i) / (t_{i+p} - t_i)`:

    B[i,p] = w[i,p] B[i,p-1] + (1 - w[i+1,p]) B[i+1,p-1]

The caller chooses `span`, so an `x` outside the knots continues the end polynomial pieces.
"""
function _bspline_basis(t, deg, span, x)
    values = [1.0]
    for p in 1:deg
        w = [(x - t[i]) / (t[i+p] - t[i]) for i in (span-p+1):span]
        values = [0.0; w .* values] .+ [(1 .- w) .* values; 0.0]
    end
    values
end

function _bspline_span(t, deg, count, x)
    # Index (1-based) of the knot span [t_i, t_{i+1}) holding x, clamped to the valid spans.
    clamp(searchsortedlast(t, x), deg + 1, count)
end

function _bspline_value(t, c, deg, x)
    span = _bspline_span(t, deg, length(c), x)
    basis = _bspline_basis(t, deg, span, x)
    sum(basis[k+1] * c[span-deg+k] for k in 0:deg)
end

function _bspline_derivative(t, c, deg)
    deg >= 1 || return (t, zeros(length(c)), 0)
    d = [deg * (c[i+1] - c[i]) / (t[i+deg+1] - t[i+1]) for i in 1:(length(c)-1)]
    (t[2:(end-1)], d, deg - 1)
end

function _bspline_collocation(t, deg, xs)
    count = length(t) - deg - 1
    matrix = zeros(length(xs), count)
    for (row, x) in enumerate(xs)
        span = _bspline_span(t, deg, count, x)
        basis = _bspline_basis(t, deg, span, x)
        for k in 0:deg
            matrix[row, span-deg+k] = basis[k+1]
        end
    end
    matrix
end

_clamped_knots(interior, lo, hi, deg) = vcat(fill(lo, deg + 1), interior, fill(hi, deg + 1))

# bspline vector: [4; degree; coefficient count; knots...; coefficients...]
const _BSPLINE_CODE = 4.0
# loess vector: [5; d; N; span; X (column-major N x d); y]
const _LOESS_CODE = 5.0

"""
`bspline(vx, vy, u, n)`: interpolating B-spline of degree `n` through the points, for `interp`.
`u` holds the ascending knot values: `rows(vx) - n + 1` of them, with `u[0] <= vx[0]` and
`u[last] >= vx[last]`; the end knots are repeated `n` more times (clamped spline).
"""
function eq_bspline(vx, vy, u, n)
    xs, ys = _sorted_points(vx, vy, "bspline")
    degree = _smooth_integer(n, "bspline", "n")
    knots = _real_column(u, "bspline")
    count = length(xs)
    degree < count || eqerror("bspline: n must be smaller than the number of points")
    length(knots) == count - degree + 1 ||
        eqerror("bspline: u needs $(count - degree + 1) elements for $count points of degree $degree")
    issorted(knots) || eqerror("bspline: u must be ascending")
    knots[1] <= Float64(real(xs[1])) && knots[end] >= Float64(real(xs[end])) ||
        eqerror("bspline: u must cover the range of vx")
    xr, yr = Float64.(real.(xs)), Float64.(real.(ys))
    t = _clamped_knots(knots[2:(end-1)], knots[1], knots[end], degree)
    # The end knots count once in `u` and `degree` more times each: N + n + 1 knots in all.
    coefficients = try
        _bspline_collocation(t, degree, xr) \ yr
    catch
        eqerror("bspline: the knots do not allow interpolation of the points")
    end
    all(isfinite, coefficients) || eqerror("bspline: the knots do not allow interpolation of the points")
    reshape(vcat(_BSPLINE_CODE, degree, count, t, coefficients), :, 1)
end

function _bspline_parts(spline)
    degree, count = Int(spline[2]), Int(spline[3])
    length(spline) == 3 + (count + degree + 1) + count || eqerror("interp: the spline vector is malformed")
    spline[4:(3+count+degree+1)], spline[(4+count+degree+1):end], degree
end

# ---------------------------------------------------------------------- loess

function _loess_terms(d, count)
    terms = [zeros(Int, d)]
    for i in 1:d
        push!(terms, [k == i ? 1 : 0 for k in 1:d])
    end
    for i in 1:d, j in i:d
        push!(terms, [k == i ? 1 : 0 for k in 1:d] .+ [k == j ? 1 : 0 for k in 1:d])
    end
    # Fewer points than terms: drop the quadratic terms, then the linear ones.
    count >= length(terms) ? terms : count >= d + 1 ? terms[1:(d+1)] : terms[1:1]
end

function _loess_point(X, y, span, at)
    points, d = size(X)
    q = clamp(ceil(Int, span * points), min(points, d + 1), points)
    dist = [norm(X[i, :] .- at) for i in 1:points]
    order = sortperm(dist)
    h = dist[order[q]]
    span > 1 && (h *= span^(1 / d))
    h = h == 0 ? 1.0 : h
    selected = order[1:q]
    weights = [(u = dist[i] / h; u < 1 ? (1 - u^3)^3 : 0.0) for i in selected]
    terms = _loess_terms(d, sum(w -> w > 0, weights))
    design = [prod((X[i, k] - at[k])^term[k] for k in 1:d) for i in selected, term in terms]
    sw = sqrt.(weights)
    solution = (design .* sw) \ (y[selected] .* sw)
    solution[1]
end

"""
`loess(vx, vy, span)` / `loess(Mx, vy, span)`: local second-order polynomial regression with
tricube weights over the nearest `span` fraction of the points; the result is for `interp`.
"""
function eq_loess(x, y, span)
    isarr(x) && all(e -> e isa Number && !(e isa Unitful.AbstractQuantity), x) || eqerror("loess needs numeric data without units")
    all(e -> imag(e) == 0, x) || eqerror("loess needs real data")
    X = size(x, 1) == 1 || size(x, 2) == 1 ? reshape(Float64.(real.(vec(x))), :, 1) : Float64.(real.(x))
    ys = _real_column(y, "loess")
    size(X, 1) == length(ys) || eqerror("loess: vx and vy must have the same number of points")
    length(ys) >= 3 || eqerror("loess needs at least three points")
    s = _real_bare(span, "loess")
    s > 0 || eqerror("loess: span must be positive")
    reshape(vcat(_LOESS_CODE, size(X, 2), size(X, 1), s, vec(X), ys), :, 1)
end

function _loess_eval(spline, at)
    d, count, span = Int(spline[2]), Int(spline[3]), spline[4]
    length(spline) == 4 + count * d + count || eqerror("interp: the loess vector is malformed")
    X = reshape(spline[5:(4+count*d)], count, d)
    y = spline[(5+count*d):end]
    if d == 1
        return _elementwise_map(at) do point
            _loess_point(X, y, span, [_real_bare(point, "interp")])
        end
    end
    point = at isa AbstractMatrix ? Float64.(real.(at)) : eqerror("interp: the loess point must be a vector")
    if size(point, 2) == 1 || size(point, 1) == 1
        length(point) == d || eqerror("interp: the point needs $d coordinates")
        return _loess_point(X, y, span, vec(point))
    end
    size(point, 2) == d || eqerror("interp: the points need $d columns")
    reshape([_loess_point(X, y, span, point[i, :]) for i in 1:size(point, 1)], :, 1)
end

# --------------------------------------------------------------------- Spline2

# Spline2 vector: [6; degree; coefficient count; Durbin-Watson; knots...; coefficients...]

function _dw(residuals)
    denominator = sum(abs2, residuals)
    denominator == 0 ? 2.0 : sum(abs2, diff(residuals)) / denominator
end

function _spline2_fit(xs, ys, sigmas, deg, knots)
    t = _clamped_knots(knots[2:(end-1)], knots[1], knots[end], deg)
    design = _bspline_collocation(t, deg, xs)
    scaled = design ./ sigmas
    coefficients = scaled \ (ys ./ sigmas)
    coefficients, t, (ys .- design * coefficients) ./ sigmas
end

"""
`Spline2(vx, vy, n, [vw], [u], [level])`: least-squares B-spline of degree `n` (verified against saved
the reference application results). `vw` holds the STANDARD DEVIATIONS of the points (a point counts `1/vw^2`) and is told
from the knots by its length, so `Spline2(x, y, n, u)` works. `u` lists ALL the knots, the two ends
included; the ends are clipped to the range of the data and only the points inside take part in the fit.
Without `u` the knots are equally spaced over the data and one interval is added at a time until the
Durbin-Watson statistic of the residuals reaches 2; the standard deviations and `level` are then
ignored. The result is the column `[n + 1; k; the k + 1 knots; the n + k
coefficients; standard error; 0; Durbin-Watson statistic; q1; q2]` for `Binterp` and `DWS`, with
`q1 = q2 = 1e30` and a negated standard error when only one degree of freedom is left. `q1` and `q2` (two
probabilities of the Durbin-Watson test) are not reproduced and are `NaN`.
"""
function eq_Spline2(vx, vy, n, vw=nothing, u=nothing, level=nothing)
    xs, ys = _sorted_points(vx, vy, "Spline2")
    xr, yr = Float64.(real.(xs)), Float64.(real.(ys))
    deg = _smooth_integer(n, "Spline2", "n")
    count = length(xr)
    blank(v) = v === nothing || (v isa AbstractMatrix && isempty(v))
    # The fourth argument is the knot vector when it does not have one element per point.
    if !blank(vw) && blank(u) && length(vw) != count
        vw, u = nothing, vw
    end
    sigmas = blank(vw) ? ones(count) : _real_column(vw, "Spline2")
    length(sigmas) == count && all(>(0), sigmas) || eqerror("Spline2: vw must hold $count positive standard deviations")
    # `level` is a probability (0 to 1) in the reference application and changed nothing in the saved results; it is only checked.
    blank(level) || 0 <= _real_bare(level, "Spline2") <= 1 || eqerror("Spline2: level must be between 0 and 1")
    target = 2.0  # between 1.873 (rejected) and 2.214 (accepted) in the saved results
    local coefficients, t, residuals, knots, used
    if !blank(u)
        knots = sort(_real_column(u, "Spline2"))
        length(knots) >= 2 || eqerror("Spline2: u needs at least two knots (its ends and the interior ones)")
        knots[1] = max(knots[1], xr[1])
        knots[end] = min(knots[end], xr[end])
        used = findall(x -> knots[1] <= x <= knots[end], xr)
        length(used) >= deg + length(knots) - 1 || eqerror("Spline2: too many knots for the points between its ends")
        coefficients, t, residuals = _spline2_fit(xr[used], yr[used], sigmas[used], deg, knots)
    else
        used = collect(1:count)
        intervals = 1
        coefficients, t, residuals = nothing, nothing, nothing
        knots = [xr[1], xr[end]]
        for k in 1:max(1, count - deg - 1)
            knots = [xr[1] + (xr[end] - xr[1]) * i / k for i in 0:k]
            coefficients, t, residuals = _spline2_fit(xr, yr, ones(count), deg, knots)
            _dw(residuals) >= target && break
        end
    end
    dof = length(used) - length(coefficients)
    dof >= 1 || eqerror("Spline2: not enough points for the knots")
    error_estimate = sqrt(sum(abs2, residuals) / dof)
    scarce = dof == 1
    reshape(vcat(deg + 1, length(knots) - 1, knots, coefficients, scarce ? -error_estimate : error_estimate, 0.0,
                 _dw(residuals), scarce ? 1e30 : NaN, scarce ? 1e30 : NaN), :, 1)
end

function _spline2_parts(b, name)
    isarr(b) && size(b, 2) == 1 && length(b) >= 12 || eqerror("$name: the argument must come from Spline2")
    degree, intervals = Int(b[1]) - 1, Int(b[2])
    length(b) == 2 + (intervals + 1) + (degree + intervals) + 5 || eqerror("$name: the argument must come from Spline2")
    knots = b[3:(3+intervals)]
    coefficients = b[(4+intervals):(3+intervals+degree+intervals)]
    clamped = _clamped_knots(knots[2:(end-1)], knots[1], knots[end], degree)
    clamped, coefficients, degree, b[end-2]
end

"`DWS(b)`: Durbin-Watson statistic of the residuals of a `Spline2` fit."
function eq_DWS(b)
    _, _, _, dw = _spline2_parts(b, "DWS")
    dw
end

"""
`Binterp(x, b)`: value of the `Spline2` spline at `x` followed by its derivatives up to the
spline degree, as a column vector; outside the knots the end polynomial piece continues.
"""
function eq_Binterp(x, b)
    t, c, degree, _ = _spline2_parts(b, "Binterp")
    point = _real_bare(x, "Binterp")
    values = Float64[]
    knots, coefficients, deg = t, c, degree
    for _ in 0:degree
        push!(values, _bspline_value(knots, coefficients, deg, point))
        deg == 0 && break
        knots, coefficients, deg = _bspline_derivative(knots, coefficients, deg)
    end
    while length(values) < degree + 1
        push!(values, 0.0)
    end
    reshape(values, :, 1)
end

# ------------------------------------------------------------------- Bicubic2D

"""
`Bicubic2D(vx, vy, Z, p, q)`: bicubic interpolation at `(p, q)`, a natural (linear-end) cubic spline
along `vy` and then along `vx` (verified against saved the reference application results; the extrapolation is the one of
`interp` of that spline); `Z[i, j]` is the value at `(vx[i], vy[j])`.
"""
function eq_Bicubic2D(vx, vy, Z, p, q)
    xs, ys = _real_column(vx, "Bicubic2D"), _real_column(vy, "Bicubic2D")
    isarr(Z) && size(Z) == (length(xs), length(ys)) ||
        eqerror("Bicubic2D: Z needs $(length(xs)) rows and $(length(ys)) columns")
    issorted(xs; lt=<=) && issorted(ys; lt=<=) || eqerror("Bicubic2D: vx and vy must be strictly ascending")
    length(xs) >= 3 && length(ys) >= 3 || eqerror("Bicubic2D needs at least three grid lines in each direction")
    grid = Float64.(real.(Z))
    xq, yq = _real_bare(p, "Bicubic2D"), _real_bare(q, "Bicubic2D")
    along_y = [eq_interp(eq_lspline(reshape(ys, :, 1), reshape(grid[i, :], :, 1)), reshape(ys, :, 1), reshape(grid[i, :], :, 1), yq) for i in eachindex(xs)]
    column = reshape(Float64.(along_y), :, 1)
    eq_interp(eq_lspline(reshape(xs, :, 1), column), reshape(xs, :, 1), column, xq)
end

# --------------------------------------------------------------------- predict

"""
Coefficients `a` (with `a[1] = 1`) of the prediction error filter of `order` by Burg's method.

The filter gives a forward error `f_t = x_t + a_2 x_{t-1} + ...` and, applied backwards, a backward
error `b_t`. An order more combines the two with a reflection coefficient `k`:

    f'_t = f_t + k b_{t-1}        b'_t = b_{t-1} + k f_t        a' = [a; 0] + k [0; reverse(a)]

Burg takes the `k` that makes `sum(f'^2 + b'^2)` smallest, `-2 sum(f b) / sum(f^2 + b^2)`. The sums are
computed again for every order: updating them loses the digits of a series that is almost predictable.
"""
function _burg_filter(series, order)
    weights = [1.0]
    forward, backward = series[2:end], series[1:(end-1)]
    for _ in 1:order
        energy = sum(abs2, forward) + sum(abs2, backward)
        # No error is left: the filter already reproduces the series.
        k = iszero(energy) ? 0.0 : -2 * dot(forward, backward) / energy
        weights = [weights; 0.0] .+ k .* [0.0; reverse(weights)]
        forward, backward = (forward .+ k .* backward)[2:end], (backward .+ k .* forward)[1:(end-1)]
    end
    weights
end

"""
`predict(v, m, n)`: `n` values past the end of `v`, from `m` linear-prediction coefficients
computed with Burg's method (maximum entropy) on all of `v`.
"""
function eq_predict(v, m, n)
    series = _real_column(v, "predict")
    order = _smooth_integer(m, "predict", "m")
    ahead = _smooth_integer(n, "predict", "n")
    order < length(series) || eqerror("predict: m must be smaller than the number of data points")
    weights = -_burg_filter(series, order)[2:end]
    for _ in 1:ahead
        # The next value is the one with no prediction error.
        push!(series, dot(weights, @view series[end:-1:(end-order+1)]))
    end
    reshape(series[(end-ahead+1):end], :, 1)
end

# ------------------------------------------------- polynomial and rational forms

"""
The polynomial interpolants at `x` of increasing order, as `(value, correction)` pairs.

Let `P[i,j]` be the value at `x` of the polynomial through the points `i` to `j`. Neville's
recurrence joins two polynomials of one order less:

    P[i,j] = ((x - x_i) P[i+1,j] - (x - x_j) P[i,j-1]) / (x_j - x_i)

The first pair is the data value nearest to `x` (the first one on a tie), with a correction of 0.
Each following order adds a neighbouring point on the side where more points are left, the left one
when they are equal. Its correction is the difference from the previous value, which follows from
the recurrence:

    P[i,j] - P[i,j-1] = (x - x_i) / (x_j - x_i) * (P[i+1,j] - P[i,j-1])
    P[i,j] - P[i+1,j] = (x - x_j) / (x_j - x_i) * (P[i+1,j] - P[i,j-1])
"""
function _neville_sequence(xs, ys, x)
    count = length(xs)
    # values[i] is P[i, i+order]
    values = float.(ys)
    first = last = argmin(abs.(xs .- x))
    pairs = [(values[first], 0.0)]
    for order in 1:(count-1)
        grows_right = count - last > first - 1
        grows_right ? (last += 1) : (first -= 1)
        kept_end = grows_right ? xs[first] : xs[last]
        correction = (x - kept_end) / (xs[last] - xs[first]) * (values[first+1] - values[first])
        values = [((x - xs[i]) * values[i+1] - (x - xs[i+order]) * values[i]) / (xs[i+order] - xs[i])
                  for i in 1:(count-order)]
        push!(pairs, (values[first], correction))
    end
    pairs
end

function _interpolation_data(vx, vy, name)
    xs, ys = _real_column(vx, name), _real_column(vy, name)
    length(xs) == length(ys) || eqerror("$name: the vectors must have the same length")
    length(xs) >= 2 || eqerror("$name needs at least two points")
    allunique(xs) || eqerror("$name: the x values must be distinct")
    xs, ys
end

"""
`polyint(vx, vy, x)`: `[value; error estimate]` of the polynomial through all points; the error
estimate is the last correction of the algorithm, with its sign.
"""
function eq_polyint(vx, vy, x)
    xs, ys = _interpolation_data(vx, vy, "polyint")
    value, correction = _neville_sequence(xs, ys, _real_bare(x, "polyint"))[end]
    reshape([value, correction], :, 1)
end

"""
`polyiter(vx, vy, x, N, e)`: polynomial interpolation raising the order up to `N` until the
correction is at most `e` times the estimate; the column `[converged (1 or 0); order reached;
value]` (verified against saved the reference application results).
"""
function eq_polyiter(vx, vy, x, N, e)
    xs, ys = _interpolation_data(vx, vy, "polyiter")
    at = _real_bare(x, "polyiter")
    maximum_order = _smooth_integer(N, "polyiter", "N"; minimum=1)
    maximum_order < length(xs) || eqerror("polyiter: N must be smaller than the number of points")
    tolerance = _real_bare(e, "polyiter")
    tolerance >= 0 || eqerror("polyiter: e must not be negative")
    steps = _neville_sequence(xs, ys, at)
    last_order = min(maximum_order, length(xs) - 1)
    for order in 1:last_order
        value, correction = steps[order+1]
        abs(correction) <= tolerance * abs(value) && return reshape([1.0, float(order), value], :, 1)
    end
    reshape([0.0, float(last_order), steps[last_order+1][1]], :, 1)
end

"""
The value at `x` of the rational function through the points and the last correction, by Stoer and
Bulirsch's recurrence, or `nothing` when the recurrence breaks down.

Let `R[i,j]` be the value at `x` of the rational function through the points `i` to `j`, whose
denominator has the degree of the numerator or one more, and `R[i,i-1] = 0`. With
`left = R[i,j-1]`, `right = R[i+1,j]` and `inner = R[i+1,j-1]`:

    R[i,j] = right + (right - left) / ((x - x_i) / (x - x_j) * (1 - (right - left) / (right - inner)) - 1)

Equal values of `inner` and `left` or `right` mean that a function in the middle of the table may not
pass through its points. The points in use are those of `polyint`: they start from the nearest one,
so the last one added is the last point, or the first when the nearest is the last.
"""
function _rational_recurrence(xs, ys, x)
    count = length(xs)
    inner, values = zeros(count - 1), ys
    for order in 1:(count-1)
        next = zeros(count - order)
        for i in eachindex(next)
            left, right = values[i], values[i+1]
            (isapprox(left, inner[i]; rtol=1e-15) || isapprox(right, inner[i]; rtol=1e-15)) && return nothing
            ratio = (x - xs[i]) / (x - xs[i+order])
            divisor = ratio * (1 - (right - left) / (right - inner[i])) - 1
            abs(divisor) <= 1e-15 * max(1, abs(ratio)) && return nothing
            next[i] = right + (right - left) / divisor
        end
        order == count - 1 && return next[1], next[1] - (argmin(abs.(xs .- x)) == count ? values[2] : values[1])
        inner, values = values[2:(end-1)], next
    end
end

"""
A solution, not all zeros, of `matrix * v = 0` for an integer matrix with more columns than rows. The
elimination stays in whole numbers: after each pivot every entry is divisible by the pivot before it.
"""
function _null_vector(matrix)
    rows = copy(matrix)
    pivots = Int[]
    diagonal = one(eltype(rows))
    for column in axes(rows, 2)
        row = length(pivots) + 1
        found = findfirst(!iszero, @view rows[row:end, column])
        if found === nothing
            # The unknowns before this column follow from it; the ones after it are zero.
            solution = zeros(eltype(rows), size(rows, 2))
            solution[column] = diagonal
            solution[pivots] = -rows[1:length(pivots), column]
            return solution
        end
        rows[[row, row + found - 1], :] = rows[[row + found - 1, row], :]
        pivot = rows[row, column]
        for other in axes(rows, 1)
            other == row && continue
            factor = rows[other, column]
            for k in axes(rows, 2)
                rows[other, k] = div(pivot * rows[other, k] - factor * rows[row, k], diagonal)
            end
        end
        push!(pivots, column)
        diagonal = pivot
    end
end

"""
The value at `x` of the rational function through the points, from its definition: the coefficients
of `p` and `q` with `p(x_i) - y_i q(x_i) = 0`, in exact arithmetic. `nothing` when the function has a
pole at `x` or when `q` is zero at a point, so that no such function passes through the points.
"""
function _rational_interpolant(xs, ys, x)
    nodes, values = (Rational{BigInt}.(collect(data)) for data in (xs, ys))
    # Whole numbers on both axes: `x` in units of 1/width, `y` in units of 1/height.
    width, height = lcm(denominator.(nodes)), lcm(denominator.(values))
    nodes, values, at = numerator.(nodes .* width), numerator.(values .* height), Rational{BigInt}(x) * width
    top = (length(nodes) - 1) ÷ 2
    bottom = length(nodes) - 1 - top
    coefficients = _null_vector([nodes .^ (0:top)' (-values .* nodes .^ (0:bottom)')])
    p, q = coefficients[1:(top+1)], coefficients[(top+2):end]
    any(node -> iszero(evalpoly(node, q)), nodes) && return nothing
    denominator_at = evalpoly(at, q)
    iszero(denominator_at) ? nothing : Float64(evalpoly(at, p) / (denominator_at * height))
end

"""
`rationalint(vx, vy, x)`: `[value; error estimate]` of the rational function through all points, whose
denominator has the degree of the numerator or one more; the error estimate is the difference from the
function through one point less, with its sign.
"""
function eq_rationalint(vx, vy, x)
    xs, ys = _interpolation_data(vx, vy, "rationalint")
    at = _real_bare(x, "rationalint")
    all(isfinite, xs) && all(isfinite, ys) && isfinite(at) || return reshape([NaN, NaN], :, 1)
    nearest = argmin(abs.(xs .- at))
    xs[nearest] == at && return reshape([ys[nearest], 0.0], :, 1)
    found = _rational_recurrence(xs, ys, at)
    if found === nothing || !all(isfinite, found)
        value = _rational_interpolant(xs, ys, at)
        value === nothing && eqerror("rationalint: the interpolating function has a pole at x, or does not exist")
        fewer = nearest == length(xs) ? (2:length(xs)) : (1:(length(xs)-1))
        previous = _rational_interpolant(xs[fewer], ys[fewer], at)
        found = value, previous === nothing ? Inf : value - previous
    end
    reshape(collect(found), :, 1)
end

"`Thielecoeff(vx, vy)`: coefficients (inverse differences) of Thiele's continued fraction."
function eq_Thielecoeff(vx, vy)
    xs, ys = _interpolation_data(vx, vy, "Thielecoeff")
    n = length(xs)
    phi = copy(ys)
    coefficients = [phi[1]]
    for k in 2:n
        for i in k:n
            phi[i] = (xs[i] - xs[k-1]) / (phi[i] - phi[k-1])
        end
        push!(coefficients, phi[k])
    end
    all(isfinite, coefficients) || eqerror("Thielecoeff: an inverse difference is not finite; reorder the points")
    reshape(coefficients, :, 1)
end

"`Thiele(vx, coeff, x)`: value at `x` of the Thiele continued fraction `coeff` from `Thielecoeff`."
function eq_Thiele(vx, coeff, x)
    xs = _real_column(vx, "Thiele")
    a = _real_column(coeff, "Thiele")
    length(a) == length(xs) || eqerror("Thiele: vx and coeff must have the same length")
    at = _real_bare(x, "Thiele")
    length(a) == 1 && return a[1]
    t = a[end]
    for k in (length(a)-1):-1:2
        t = a[k] + (at - xs[k]) / t
    end
    a[1] + (at - xs[1]) / t
end
