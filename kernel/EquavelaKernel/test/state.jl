using Test
using JSON3
using EqRuntime
using EquavelaKernel

state_call(method, params, binaries=Vector{UInt8}[]) = EquavelaKernel.default_handler(
    method, JSON3.read(JSON3.write(params)), EquavelaKernel.RequestContext(1, IOBuffer(), 0), binaries)

function run_regions(worksheet, regions; reset=false)
    params = JSON3.read(JSON3.write(Dict("worksheet" => worksheet, "reset" => reset, "regions" => regions)))
    result = EquavelaKernel.default_handler("evaluate", params, EquavelaKernel.RequestContext(1, IOBuffer(), 0), Vector{UInt8}[])
    result.result["regions"]
end

@testset "EquavelaKernel worksheet state" begin
    # A calculated worksheet: values, a function, a range, a value shown twice and a handle.
    run_regions("st-a", [
        Dict("id" => "r1", "code" => "m_v1 = [1.0 2.0; 3.0 4.0]", "value" => "m_v1"),
        Dict("id" => "r2", "code" => "f_v1 = let\n    f_v1(x) = eq_mul(x, m_v1)\n    f_v1\nend"),
        Dict("id" => "r3", "code" => "i_v1 = eq_range(0.0, 3.0)"),
        Dict("id" => "r4", "value" => "m_v1"),
        Dict("id" => "r5", "value" => "eq_add(m_v1, 1.0)"),
        Dict("id" => "r6", "code" => "h_v1 = Ref(1)"),
    ]; reset=true)
    snapshot = state_call("state_snapshot", Dict("worksheet" => "st-a", "regions" => [
        Dict("id" => "r1", "defined" => ["m_v1"]), Dict("id" => "r2", "defined" => ["f_v1"]),
        Dict("id" => "r3", "defined" => ["i_v1"]), Dict("id" => "r4", "defined" => []),
        Dict("id" => "r5", "defined" => []), Dict("id" => "r6", "defined" => ["h_v1"]),
        Dict("id" => "r7", "defined" => ["nope_v1"]),
    ]))
    regions = Dict(r["id"] => r for r in snapshot.result["regions"])
    table = snapshot.payloads[1]
    values = state_values(table)
    # The matrix bound to m_v1 and shown by r1 and r4 is one value of the table.
    @test regions["r1"]["bindings"][1]["value"] == regions["r1"]["result"] == regions["r4"]["result"]
    @test length(values) == 3
    @test values[regions["r1"]["result"]+1] == [1.0 2.0; 3.0 4.0]
    @test regions["r2"]["bindings"][1]["function"] == true
    @test values[regions["r3"]["bindings"][1]["value"]+1] isa EqRuntime.EqRange
    @test values[regions["r5"]["result"]+1] == [2.0 3.0; 4.0 5.0]
    @test regions["r6"]["bindings"][1]["missing"] == true
    @test regions["r7"]["bindings"][1]["missing"] == true

    # Restoring into a fresh module binds the values and runs the function definition only.
    @test state_call("state_load", Dict("worksheet" => "st-a"), [table])["values"] == 3
    out = run_regions("st-a", [
        Dict("id" => "r1", "restore" => Dict("bindings" => [["m_v1", regions["r1"]["bindings"][1]["value"]]], "result" => regions["r1"]["result"])),
        Dict("id" => "r2", "code" => "f_v1 = let\n    f_v1(x) = eq_mul(x, m_v1)\n    f_v1\nend", "restore" => Dict("bindings" => [])),
        Dict("id" => "r3", "restore" => Dict("bindings" => [["i_v1", regions["r3"]["bindings"][1]["value"]]])),
        Dict("id" => "r5", "restore" => Dict("bindings" => [], "result" => regions["r5"]["result"])),
        Dict("id" => "r8", "value" => "eq_add(f_v1(2.0), eq_sum(i -> i, i_v1))"),
    ]; reset=true)
    @test [r["status"] for r in out] == ["restored", "restored", "restored", "restored", "ok"]
    @test out[5]["value"]["storage"]["values"][1]["value"] == 2.0 + 6.0
    # The restored values are snapshotted again without the stored state.
    state_call("state_load", Dict("worksheet" => "st-a"))
    again = state_call("state_snapshot", Dict("worksheet" => "st-a", "regions" => [
        Dict("id" => "r1", "defined" => ["m_v1"]), Dict("id" => "r5", "defined" => [])]))
    @test length(state_values(again.payloads[1])) == 2

    # A name that is not a sheet identifier, an index out of the table or no loaded state fail
    # the region only.
    state_call("state_load", Dict("worksheet" => "st-a"), [table])
    bad = run_regions("st-a", [
        Dict("id" => "b1", "restore" => Dict("bindings" => [["EqRuntime", 0]])),
        Dict("id" => "b2", "restore" => Dict("bindings" => [["x_v1", 99]])),
    ])
    @test [r["status"] for r in bad] == ["error", "error"]
    state_call("state_load", Dict("worksheet" => "st-a"))
    gone = run_regions("st-a", [Dict("id" => "b3", "restore" => Dict("bindings" => [["x_v1", 0]]))])
    @test gone[1]["status"] == "error"
    @test_throws EquavelaKernel.KernelFailure state_call("state_load", Dict("worksheet" => "st-a"), [UInt8[1, 2, 3]])
end
