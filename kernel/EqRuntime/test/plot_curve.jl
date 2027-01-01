@testset "Dirac impulses of a plotted curve" begin
    δ = eq_dirac
    sample = eq_range(-10.0, -9.96, 10.0)   # 501 values
    # The x and the weight of every impulse of `f` over `range`.
    function impulses(f, range=sample)
        curve, found = eq_plot_curve(f, range)
        @test size(curve) == (length(range), 1)
        [(range.start + found[row, 1] * range.step, found[row, 2]) for row in axes(found, 1)]
    end
    matches(found, expected) = length(found) == length(expected) &&
        all(isapprox(a[1], b[1]; atol=1e-9) && isapprox(a[2], b[2]; rtol=1e-9) for (a, b) in zip(found, expected))

    # A curve without impulses is the plain column of its values.
    @test eq_plot_curve(t -> t^2, sample) == eq_map_range(t -> t^2, sample)
    @test eq_plot_curve(t -> δ(t - 50), sample) == zeros(501, 1)

    # The impulse is at 1, a value of the sample, and the rest of the curve has no gap there.
    h(t) = δ(t - 1) + exp(-t)
    curve, _ = eq_plot_curve(h, sample)
    @test curve ≈ eq_map_range(t -> exp(-t), sample)
    @test matches(impulses(h), [(1, 1)])

    # Between two values of the sample, with a weight that depends on t and a scaled argument.
    @test matches(impulses(t -> 3 * δ(t - 0.0123)), [(0.0123, 3)])
    @test matches(impulses(t -> -2 * t * δ(t - 1.5)), [(1.5, -3)])
    @test matches(impulses(t -> δ(2t + 1)), [(-0.5, 0.5)])
    @test matches(impulses(t -> δ(t^2 - 2)), [(-sqrt(2), 1 / (2sqrt(2))), (sqrt(2), 1 / (2sqrt(2)))])
    @test matches(impulses(t -> δ(t^2 - 1)), [(-1, 0.5), (1, 0.5)])
    # A train, two impulses at one point, two that cancel, one in a branch.
    @test matches(impulses(t -> sum(k * δ(t - k) for k in 1:4)), [(k, k) for k in 1:4])
    @test matches(impulses(t -> δ(t) + 2 * δ(3t)), [(0, 1 + 2 / 3)])
    @test eq_plot_curve(t -> δ(t) - δ(-t), sample) == zeros(501, 1)
    @test matches(impulses(t -> t < 3 ? δ(t - 2) + δ(t - 5) : 0.0), [(2, 1)])
    # A weight of 0 draws nothing, and an argument that jumps over 0 has no root.
    @test eq_plot_curve(t -> t * δ(t), sample) == zeros(501, 1)
    @test eq_plot_curve(t -> δ(floor(t) + 0.5), sample) == zeros(501, 1)

    # At the ends of the range, in a descending range, and with units.
    @test matches(impulses(t -> δ(t) + δ(t - 2), eq_range(0.0, 0.5, 2.0)), [(0, 1), (2, 1)])
    @test matches(impulses(t -> δ(t - 1.2), eq_range(2.0, 1.5, 0.0)), [(1.2, 1)])
    _, found = eq_plot_curve(t -> 4u"m" * δ(t - 1u"s"), eq_range(0.0u"s", 0.3u"s", 3.0u"s"))
    @test found ≈ [1/0.3 4.0]

    # The quadrature of an integrand with an impulse adds none to the curve.
    @test size(eq_plot_curve(t -> eq_integral(u -> exp(-u) + δ(u - 20), 0.0, 1.0) * t, eq_range(0.0, 3.0))) == (4, 1)

    # What an arrow cannot show is an error.
    @test_throws EqError eq_plot_curve(t -> δ(t - 1)^2, sample)
    @test_throws EqError eq_plot_curve(t -> δ(t^2), eq_range(-2.0, 2.0))
    @test_throws EqError eq_plot_curve(t -> im * δ(t), sample)
    @test_throws EqError eq_plot_curve(t -> eq_derivative(δ, t), sample)
    # Outside a plot the value at 0 is still an error.
    @test_throws EqError eq_map_range(h, eq_range(-2.0, 2.0))
end

@testset "impulses(f, a, b)" begin
    δ = eq_dirac
    h(t) = 2 * δ(t - 1) + exp(-t)
    @test eq_impulses(h, 0.0, 10.0) == [1.0 2.0]
    # The limits belong to the interval, in either order.
    @test eq_impulses(h, 1.0, 5.0) == [1.0 2.0]
    @test eq_impulses(h, 0.0, 1.0) == [1.0 2.0]
    @test eq_impulses(h, 10.0, 0.0) == [1.0 2.0]
    # No impulse: a matrix with two columns and no rows.
    @test size(eq_impulses(h, 2.0, 3.0)) == (0, 2)
    @test size(eq_impulses(exp, 0.0, 1.0)) == (0, 2)
    # A train, a weight that depends on t, a nonlinear argument, two impulses at one point.
    @test eq_impulses(t -> sum(k * δ(t - k) for k in 1:4), 0.0, 10.0) ≈ [1 1; 2 2; 3 3; 4 4]
    @test eq_impulses(t -> -2 * t * δ(t - 1.5), 0.0, 10.0) ≈ [1.5 -3.0]
    @test eq_impulses(t -> δ(eq_sin(t)), -4.0, 4.0) ≈ [-π 1; 0 1; π 1]
    @test eq_impulses(t -> δ(t^2 - 2), 0.0, 3.0) ≈ [sqrt(2) 1/(2sqrt(2))] rtol = 1e-14
    @test eq_impulses(t -> δ(t - 1) + 2 * δ(3t - 3), 0.0, 3.0) ≈ [1 5/3]
    # Complex weights, and units in both columns.
    @test eq_impulses(ω -> im * δ(ω + 2) - im * δ(ω - 2), -5.0, 5.0) ≈ [-2 im; 2 -im]
    found = eq_impulses(t -> 4u"m" * δ(t - 1500u"ms"), 0.0u"s", 3000.0u"ms")
    @test found[1, 1] ≈ 1.5u"s" && found[1, 2] ≈ 4.0u"m"

    @test_throws EqError eq_impulses(3.0, 0.0, 1.0)
    @test_throws EqError eq_impulses(h, 1.0, 1.0)
    @test_throws EqError eq_impulses(h, 0.0, Inf)
    @test_throws EqError eq_impulses(h, 0.0, 1.0im)
    @test_throws EqError eq_impulses(h, 0.0, 1.0u"s")
    @test_throws EqError eq_impulses(h, 0.0)
    @test_throws EqError eq_impulses(t -> [t δ(t)], -1.0, 1.0)
    @test_throws EqError eq_impulses(t -> δ(t)^2, -1.0, 1.0)
    @test_throws EqError eq_impulses(t -> eq_derivative(δ, t), -1.0, 1.0)
end
