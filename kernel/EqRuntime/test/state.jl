@testset "worksheet state bytes" begin
    same(a, b) = typeof(a) === typeof(b) && isequal(a, b)
    function round_trip(value)
        bytes = state_bytes(value)
        @test bytes !== nothing
        back = state_value(bytes)
        @test same(back, value)
        back
    end
    metre = eq_unit("m")
    # Literals would concatenate the inner matrices: the cells are set one by one.
    mixed = Matrix{Any}(undef, 2, 2)
    mixed[1, 1], mixed[1, 2], mixed[2, 1], mixed[2, 2] = 1.0, "a", [1.0 2.0], nothing
    nested = Matrix{Matrix{Float64}}(undef, 2, 1)
    nested[1], nested[2] = fill(1.0, 1, 1), [1.0 2.0]
    deep = Matrix{Any}(undef, 1, 1)
    deep[1] = fill(Any["x"], 1, 1)
    values = Any[
        nothing, 1.5, -0.0, NaN, Inf, -Inf, reinterpret(Float64, 0x7ff8000000000123),
        complex(1.0, -0.0), complex(NaN, 2.0), Int64(7), typemax(Int64), "", "ä ∑ x",
        3.0 * metre, complex(1.0, 2.0) * metre, 2.0 * eq_unit("N") / eq_unit("s")^2,
        sqrt(4.0 * metre),
        eq_range(0.0, 15.0), eq_range(1.0, 1.5, 3.0), eq_range(0.0 * metre, 2.0 * metre),
        [1.0 2.0; 3.0 4.0], Matrix{Float64}(undef, 0, 3), ComplexF64[1 2im; 3 4],
        Int64[1 2 3], ["a" "b"; "c" "d"], [1.0, 2.0, 3.0],
        mixed, Any[1.0; 2.0;;], Matrix{Any}(undef, 0, 0), nested, deep,
        [1.0 * metre 2.0 * metre], zeros(2, 2, 2),
    ]
    for value in values
        round_trip(value)
    end
    # The bits of a NaN and the sign of a zero survive.
    @test reinterpret(UInt64, round_trip(reinterpret(Float64, 0x7ff8000000000123))) == 0x7ff8000000000123
    @test signbit(round_trip(-0.0))
    # A table keeps its values in order.
    table = state_table([state_bytes(v) for v in values])
    back = state_values(table)
    @test length(back) == length(values) && all(same.(back, values))
    # Types outside the format have no bytes.
    @test state_bytes(x -> x) === nothing
    @test state_bytes(Any[1.0, sin]) === nothing
    @test state_bytes(1 // 2) === nothing
    @test state_bytes(big(1)) === nothing
    @test state_bytes(Float32(1)) === nothing
    @test state_bytes(true) === nothing
    @test state_bytes(OpaqueHandle("h", "T", "t")) === nothing
    # Broken bytes fail, they never build another value.
    bytes = state_bytes([1.0 2.0])
    @test_throws ArgumentError state_value(bytes[1:end-1])
    @test_throws ArgumentError state_value(vcat(bytes, 0x00))
    @test_throws ArgumentError state_value(UInt8[0x63])
    @test_throws ArgumentError state_values(UInt8[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f])
end
