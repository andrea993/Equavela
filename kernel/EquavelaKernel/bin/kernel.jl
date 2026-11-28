# Entry point. Launch with `julia --startup-file=no --project=kernel/EquavelaKernel`.
include(joinpath(@__DIR__, "julia_version.jl"))
let message = julia_version_error()
    if message !== nothing
        println(stderr, "ERROR: ", message)
        exit(1)
    end
end

try
    @eval using EquavelaKernel
    @eval using EqRuntime

    let address = get(ENV, "EQUAVELA_RPC_ADDRESS", "")
        if isempty(address)
            protocol_out = stdout
            redirect_stdout(stderr)
            Base.exit_on_sigint(false)
            Base.invokelatest(() -> EquavelaKernel.serve(stdin, protocol_out))
        else
            Base.exit_on_sigint(false)
            Base.include(EquavelaKernel, joinpath(@__DIR__, "terminal.jl"))
            Base.invokelatest(() -> EquavelaKernel.run_terminal_kernel(address, get(ENV, "EQUAVELA_RPC_TOKEN", "")))
            exit(0)
        end
    end
catch exception
    # In terminal mode Julia is started with `-i`: without an explicit `exit(1)` an uncaught
    # startup error leaves Julia waiting at an interactive prompt instead of failing fast.
    showerror(stderr, exception, catch_backtrace())
    println(stderr)
    flush(stderr)
    exit(1)
end
