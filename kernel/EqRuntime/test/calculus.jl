# Numeric integral and derivatives (src/calculus.jl).

@testset "integral: finite limits" begin
    @test eq_integral(x -> eq_pow(x, 2.0), 0.0, 3.0) ≈ 9.0 atol = 1e-12
    @test eq_integral(x -> eq_sin(x), 0.0, pi) ≈ 2.0 atol = 1e-12
    @test eq_integral(x -> eq_pow(x, 2.0), 3.0, 0.0) ≈ -9.0 atol = 1e-12   # reversed
    @test eq_integral(x -> x, 2.0, 2.0) == 0.0                              # equal limits
    @test eq_integral(x -> eq_pow(x, 3.0), -1, 1) ≈ 0.0 atol = 1e-14        # odd, integer limits
    @test eq_integral(x -> eq_ln(x), 0.0, 1.0) ≈ -1.0 atol = 1e-8           # integrable singularity
    @test eq_integral(x -> eq_div(1.0, eq_add(1.0, eq_mul(25.0, eq_pow(x, 2.0)))), -1.0, 1.0) ≈
          2 * atan(5.0) / 5 atol = 1e-12
    @test eq_integral(x -> eq_sin(eq_mul(50.0, x)), 0.0, 10.0) ≈ (1 - cos(500.0)) / 50 atol = 1e-9
    # complex values and complex integrands
    @test eq_integral(x -> eq_exp(eq_mul(1.0im, x)), 0.0, pi) ≈ 2.0im atol = 1e-12
end


@testset "integral: infinite limits" begin
    @test eq_integral(x -> eq_exp(eq_neg(x)), 0.0, Inf) ≈ 1.0 atol = 1e-9
    # a test worksheet: ∫[t ∈ 0..∞] e^-(t/τ) = τ
    tau = 2.5
    @test eq_integral(t -> eq_exp(eq_neg(eq_div(t, tau))), 0.0, Inf) ≈ tau atol = 1e-8
    @test eq_integral(x -> eq_exp(eq_neg(eq_pow(x, 2.0))), -Inf, Inf) ≈ sqrt(pi) atol = 1e-8
    @test eq_integral(x -> eq_exp(x), -Inf, 0.0) ≈ 1.0 atol = 1e-9
    @test eq_integral(x -> eq_exp(eq_neg(x)), Inf, 0.0) ≈ -1.0 atol = 1e-9
    @test eq_integral(x -> eq_div(1.0, eq_pow(x, 2.0)), 1.0, Inf) ≈ 1.0 atol = 1e-8
    @test_throws EqError eq_integral(x -> x, Inf, Inf)
    @test_throws EqError eq_integral(x -> x, 0.0, Inf)       # diverges
end

@testset "integral: matrices (Lyapunov X = ∫ e^(At) Q e^(A^T t))" begin
    # scalar case: A = -1, Q = 2: X = 1
    a, q = [-1.0;;], [2.0;;]
    x = eq_integral(t -> eq_mul(eq_mul(eq_exp(eq_mul(-1.0, t)), q), eq_exp(eq_mul(-1.0, t))), 0.0, Inf)
    @test x ≈ [1.0;;] atol = 1e-8
    m = eq_integral(t -> [1.0 t; 0.0 eq_mul(2.0, t)], 0.0, 1.0)
    @test m ≈ [1.0 0.5; 0.0 1.0] atol = 1e-12
end

@testset "integral: units and errors" begin
    meter, second = u"m", u"s"
    @test eq_integral(t -> eq_mul(2.0, t), 0.0 * second, 3.0 * second) ≈ 9.0 * second^2 atol = 1e-12 * second^2
    v = eq_integral(t -> 2.0 * meter / second, 0.0 * second, 3.0 * second)
    @test unit(v) == meter
    @test ustrip(v) ≈ 6.0
    @test ustrip(eq_integral(t -> t, 0.0 * u"km", 1000.0 * u"m")) ≈ 0.5 atol = 1e-9
    @test_throws EqError eq_integral(t -> t, 0.0 * second, 1.0 * meter)
    @test_throws EqError eq_integral(t -> t, 0.0 * second, 1.0)
    @test_throws EqError eq_integral(t -> "a", 0.0, 1.0)
    @test_throws EqError eq_integral(t -> t, 0.0 + 1.0im, 2.0)
    @test_throws EqError eq_integral(3.0, 0.0, 1.0)
    @test_throws EqError eq_integral(t -> t, 0.0)
    @test_throws EqError eq_integral(t -> eq_div(1.0, t), 0.0, 1.0)  # not integrable
end

@testset "integral: TOL scales the accuracy" begin
    f = x -> eq_exp(eq_neg(eq_pow(x, 2.0)))
    exact = 0.7468241328124270
    fine = eq_integral(f, 0.0, 1.0)
    loose = with_tol(() -> eq_integral(f, 0.0, 1.0), 0.5)
    @test abs(fine - exact) <= abs(loose - exact) + 1e-15
    @test with_tol(() -> eq_integral(f, 0.0, 1.0), 1e-9) ≈ exact atol = 1e-13
end

@testset "integral: nested integrals of a function with jumps" begin
    calls = Ref(0)
    double(f, a, b) = eq_integral(x -> eq_integral(y -> (calls[] += 1; f(x, y)), a, b), a, b)
    polygon(x, y) = (y > 0.1 && y < 0.2 + 0.7x && y < 1.7 - 1.1x && x > 0.13) ? 1.0 : 0.0
    @test double(polygon, 0.0, 1.5) ≈ 0.51972136 rtol = 1e-3
    @test calls[] < 2_000_000
    @test double((x, y) -> x^2 + y^2 < 1 ? 1.0 : 0.0, -1.2, 1.2) ≈ pi rtol = 1e-3
    # Zero by symmetry: there is no relative accuracy to reach.
    calls[] = 0
    @test double((x, y) -> (abs(x) + abs(y) < 0.83 ? x * y : 0.0), -1.0, 1.0) ≈ 0.0 atol = 1e-3
    @test calls[] < 2_000_000
    # A smooth integrand keeps the full accuracy, at a small cost.
    calls[] = 0
    @test double((x, y) -> eq_exp(-x - y), 0.0, 1.0) ≈ (1 - exp(-1))^2 rtol = 1e-9
    @test calls[] < 10_000
    # A single integral keeps the full accuracy at a jump, also after a nested one.
    @test eq_integral(x -> x < 0.3712 ? 1.0 : 0.0, 0.0, 1.0) ≈ 0.3712 rtol = 1e-8
    # A nested integral that diverges is still an error.
    @test_throws EqError double((x, y) -> eq_div(1.0, y), 0.0, 1.0)
end

@testset "derivative" begin
    @test eq_derivative(x -> eq_pow(x, 3.0), 2.0) ≈ 12.0 atol = 1e-8
    @test eq_derivative(x -> eq_sin(x), 0.0) ≈ 1.0 atol = 1e-9
    @test eq_derivative(x -> eq_exp(x), 1.0) ≈ exp(1.0) atol = 1e-8
    @test eq_derivative(x -> eq_ln(x), 0.01) ≈ 100.0 rtol = 1e-7     # small x, near the singularity
    @test eq_derivative(x -> eq_abs(x), 2.0) ≈ 1.0 atol = 1e-8
    @test eq_derivative(x -> 5.0, 3.0) ≈ 0.0 atol = 1e-8
    @test eq_derivative(x -> eq_pow(x, 5.0), 1.5, 5) ≈ 120.0 rtol = 1e-4
    @test eq_derivative(x -> eq_pow(x, 4.0), 2.0, 3) ≈ 48.0 rtol = 1e-5
    @test eq_derivative(x -> eq_exp(x), 0.0, 4) ≈ 1.0 rtol = 1e-4
    @test eq_derivative(x -> eq_sin(x), 1.0, 0) ≈ sin(1.0)
    # complex values, complex point, matrices
    @test eq_derivative(x -> eq_exp(eq_mul(1.0im, x)), 0.0) ≈ 1.0im atol = 1e-8
    @test eq_derivative(x -> eq_pow(x, 2.0), 1.0 + 1.0im) ≈ 2.0 + 2.0im atol = 1e-7
    @test eq_derivative(x -> [x eq_pow(x, 2.0)], 3.0) ≈ [1.0 6.0] atol = 1e-7
    # f′(x) with a function value
    @test eq_derivative(eq_cos, 0.5) ≈ -sin(0.5) atol = 1e-8
end

@testset "derivative: units and errors" begin
    meter, second = u"m", u"s"
    v = eq_derivative(t -> 3.0 * meter * eq_pow(t, 2.0) / second^2, 2.0 * second)
    @test unit(v) == meter / second
    @test ustrip(v) ≈ 12.0 atol = 1e-7
    w = eq_derivative(t -> eq_pow(t, 3.0), 1.0 * second, 2)
    @test unit(w) == second
    @test ustrip(w) ≈ 6.0 atol = 1e-6
    @test_throws EqError eq_derivative(x -> x, 1.0, 1.5)
    @test_throws EqError eq_derivative(x -> x, 1.0, -1)
    @test_throws EqError eq_derivative(x -> "a", 1.0)
    @test_throws EqError eq_derivative(3.0, 1.0)
    @test_throws EqError eq_derivative(x -> x)
    @test_throws EqError eq_derivative(x -> NaN, 1.0)
end

@testset "Jacobian" begin
    f = x -> [x[1]^2*x[2] + x[2]^2*x[3]; sin(x[1]*x[2]);;]
    x = [2.0; 3.0; 5.0;;]
    expected = [12.0 34.0 9.0; 3cos(6.0) 2cos(6.0) 0.0]
    @test eq_jacob(f, x) ≈ expected atol=1e-7
    @test eq_jacob(f, x, 2) ≈ expected[:, 1:2] atol=1e-7
    @test with_origin(() -> eq_jacob(v -> [eq_index(v, 1)^2 + eq_index(v, 2);;], x), 1) ≈ [4.0 1.0 0.0] atol=1e-7
    @test eq_jacob(x -> [im*x[1]^2;;], [2.0;;]) ≈ [4im;;] atol=1e-7
    @test_throws EqError eq_jacob(f, x, 4)
    @test_throws EqError eq_jacob(f, x, 1.5)
    @test_throws EqError eq_jacob(f, [1.0 2.0])
    @test_throws EqError eq_jacob(x -> 1.0, x)
end

@testset "derivative: automatic differentiation and finite differences" begin
    # Exact through the worksheet operators.
    @test eq_derivative(x -> eq_sin(x), 1.0) == cos(1.0)
    @test eq_derivative(x -> eq_pow(x, 3.0), 2.0, 2) == 12.0
    @test eq_derivative(x -> eq_mul(eq_exp(x), eq_pow(x, 2.0)), 0.5) ≈ exp(0.5) * (0.25 + 1.0) rtol = 1e-15
    # A derivative in the exponent keeps its logarithm.
    @test eq_derivative(a -> eq_pow(2.0, a), 3.0) ≈ 8 * log(2.0) rtol = 1e-14
    # Finite differences on request, to the requested accuracy.
    fd = eq_derivative(x -> eq_sin(x), 1.0; derivatives="finite-differences")
    @test fd ≈ cos(1.0) rtol = 1e-10
    @test eq_derivative(x -> eq_sin(x), 1.0; derivatives="finite-differences", tolerance=1e-3) ≈ cos(1.0) rtol = 1e-6
    # A function that refuses dual numbers falls back to finite differences.
    floats_only = x -> sin(Float64(x))
    @test eq_derivative(floats_only, 1.0) ≈ cos(1.0) rtol = 1e-10
    differences(f, x, n=1; options...) = eq_derivative(f, x, n; derivatives="finite-differences", options...)
    @test differences(eq_exp, 1.0, 2) ≈ exp(1.0) rtol = 1e-9
    @test differences(x -> eq_div(1.0, x), 0.1, 3) ≈ -6e4 rtol = 1e-7
    @test differences(x -> eq_pow(x, 4.0), 2.0, 3) ≈ 48.0 rtol = 1e-9
    @test differences(x -> 5.0, 3.0) == 0.0
    # The first steps are longer than a period of the function.
    @test differences(x -> eq_sin(50x), 1.0) ≈ 50cos(50.0) rtol = 1e-9
    # Complex values and points, matrices, units, and a function that is complex on one side only.
    @test differences(x -> eq_exp(eq_mul(1.0im, x)), 0.3) ≈ im * exp(0.3im) rtol = 1e-10
    @test differences(x -> eq_pow(x, 2.0), 1.0 + 1.0im) ≈ 2.0 + 2.0im rtol = 1e-10
    @test differences(x -> [x eq_pow(x, 2.0)], 3.0) ≈ [1.0 6.0] rtol = 1e-10
    @test eltype(differences(x -> [x eq_pow(x, 2.0)], 3.0)) <: Real
    speed = differences(t -> 3.0u"m" * eq_pow(t, 2.0) / u"s"^2, 2.0u"s")
    @test unit(speed) == u"m/s"
    @test ustrip(speed) ≈ 12.0 rtol = 1e-10
    mixed = differences(x -> real(x) < 1.95 ? complex(x^2) : x^2, 2.0)
    @test mixed ≈ 4.0 rtol = 1e-10
    @test_throws EqError eq_derivative(x -> x, 1.0; derivatives="magic")
    @test_throws EqError eq_derivative(x -> x, 1.0; derivatives="finite-differences", tolerance=-1)
end

@testset "derivative next to a removable pole" begin
    # `(x + 2)^2` cancels: what is left is `reduced`, whose derivatives are exact.
    reduced(x) = (x + 4)^2 / ((x + 1) * (x + 3)^3)
    f(x) = eq_mul(eq_pow(eq_add(x, 2.0), 2.0), (x + 4)^2 / ((x + 1) * (x + 2)^2 * (x + 3)^3))
    for d in (1e-15, 1e-14, 1e-12, 1e-9, 1e-6, 1e-3), n in (1, 2)
        x = -2 * (1 + d)
        @test eq_derivative(f, x, n) ≈ eq_derivative(reduced, x, n) rtol = 1e-7
    end
    # With units and for a matrix.
    speed = eq_derivative(t -> f(ustrip(t)) * u"m", -2 * (1 + 1e-15) * u"s")
    @test unit(speed) == u"m/s"
    @test ustrip(speed) ≈ 4.0 rtol = 1e-9
    @test eq_derivative(x -> [f(x) x], -2 * (1 + 1e-15)) ≈ [4.0 1.0] rtol = 1e-9

    # The exact value stands for a steep function, a corner, a zero derivative and a tiny x.
    @test eq_derivative(x -> sin(1 / x), 1e-9) == EqRuntime.ad_derivative(x -> sin(1 / x), 1e-9, 1)
    @test eq_derivative(x -> eq_abs(1 - x), 1.0) == EqRuntime.ad_derivative(x -> eq_abs(1 - x), 1.0, 1)
    @test eq_derivative(x -> (x - 1)^2, 1.0) == 0.0
    @test eq_derivative(eq_sin, pi / 2) == cos(pi / 2)
    @test eq_derivative(eq_ln, 1e-300) ≈ 1e300 rtol = 1e-14
    @test eq_derivative(x -> sqrt(x - 1), nextfloat(1.0)) == 1 / (2 * sqrt(eps()))
    # Rounding that the finite differences cannot remove either leaves the exact method's value.
    @test eq_derivative(x -> sin(1 / x), 1e-18) == EqRuntime.ad_derivative(x -> sin(1 / x), 1e-18, 1)
end

@testset "integrals of Dirac impulses" begin
    # ∫ x²·δ_ℝ(x − 2) dx over [0, 3] = 4; a regular part adds its integral
    @test eq_impulse_integral(nothing, 0.0, 3.0, [(x -> x^2, x -> x - 2)]) ≈ 4.0
    @test eq_impulse_integral(x -> 1.0, 0.0, 3.0, [(x -> x^2, x -> x - 2)]) ≈ 7.0
    # scaled argument: δ_ℝ(2x − 2) = δ_ℝ(x − 1)/2
    @test eq_impulse_integral(nothing, 0.0, 3.0, [(x -> 3.0, x -> 2x - 2)]) ≈ 1.5
    # outside the limits, at a limit (half), reversed limits, infinite limits
    @test eq_impulse_integral(nothing, 0.0, 1.0, [(x -> 1.0, x -> x - 2)]) == 0.0
    @test eq_impulse_integral(nothing, 0.0, 1.0, [(x -> 1.0, x -> x)]) ≈ 0.5
    @test eq_impulse_integral(nothing, 3.0, 0.0, [(x -> x, x -> x - 2)]) ≈ -2.0
    @test eq_impulse_integral(nothing, -Inf, Inf, [(x -> cos(x), x -> x)]) ≈ 1.0
    @test eq_impulse_integral(nothing, 0.0, Inf, [(x -> exp(-x), x -> x - 1)]) ≈ exp(-1)
    # units: ∫ δ_ℝ(t − 1 s) dt = 1
    @test eq_impulse_integral(nothing, 0.0u"s", 3.0u"s", [(t -> 1.0, t -> t - 1.0u"s")]) ≈ 1.0
    # an argument that is not linear, or a delta at a constant 0, is an error
    @test_throws EqError eq_impulse_integral(nothing, 0.0, 3.0, [(x -> 1.0, x -> x^2 - 1)])
    @test_throws EqError eq_impulse_integral(nothing, 0.0, 3.0, [(x -> 1.0, x -> 0.0)])
end
