# Bridge between the canonical worksheet AST and SymPy.
#
# This file is not included by `EquavelaKernel.jl` at load time: its source text is stored in
# a constant and evaluated on the first symbolic request or by the warm-up task
# (symbolic.jl), so `using PythonCall` (which resolves the Python environment and loads
# libpython) never delays the handshake or the numeric requests.
#
# Input and output are plain Julia data (`Dict{String,Any}`, `Vector{Any}`, numbers and
# strings) shaped like the serde JSON of `core/src/ast.rs`: every expression is a dictionary
# with a "type" key ("Num", "Ident", "Add", ...). No SymPy text parsing is involved in either
# direction.

module SymbolicBridge

using PythonCall

export evaluate, import_sympy!, warm_up!, versions, SymbolicError

const sp = PythonCall.pynew()
const algebraic_substitute = PythonCall.pynew()
const algebraic_replace = PythonCall.pynew()
const algebraic_collect = PythonCall.pynew()

"""
    SymbolicError(category, message)

A failure that is reported to the host as `{status: "error", error: {category, message}}`
.
"""
struct SymbolicError <: Exception
    category::String
    message::String
end

unsupported(what) = throw(SymbolicError("unsupported", "$what is not supported in a symbolic evaluation yet"))
invalid(message) = throw(SymbolicError("invalid", message))

function import_sympy!()
    sympy = pyimport("sympy")
    assumptions = pyimport("sympy.assumptions")
    # SymPy's solver accesses the submodule through its parent package.
    pyhasattr(sympy, "assumptions") || pysetattr(sympy, "assumptions", assumptions)
    PythonCall.pycopy!(sp, sympy)
    namespace = pydict()
    source = getfield(parentmodule(@__MODULE__), :ALGEBRAIC_SUBSTITUTION_SOURCE)
    pyexec(source, namespace)
    PythonCall.pycopy!(algebraic_substitute, namespace["substitute_relation"])
    PythonCall.pycopy!(algebraic_replace, namespace["algebraic_substitute"])
    PythonCall.pycopy!(algebraic_collect, namespace["collect_expression"])
    return nothing
end

function versions()
    return (python=pyconvert(String, pyimport("platform").python_version()),
        sympy=pyconvert(String, sp.__version__))
end

# --------------------------------------------------------------------------------------
# Names and context
# --------------------------------------------------------------------------------------

"""The text key of a `Name` (base text, literal subscripts joined with `_`)."""
function name_key(name)
    segments = name["segments"]
    isempty(segments) && invalid("the expression is incomplete (an empty variable)")
    io = IOBuffer()
    for (index, segment) in enumerate(segments)
        index > 1 && segment["subscript"] && write(io, '_')
        write(io, segment["text"])
    end
    return String(take!(io))
end

mutable struct Context
    vars::Dict{String,Any}            # variable definitions bound so far
    funs::Dict{String,Any}            # function definitions bound so far (`Lambda`s)
    free::Vector{String}              # names that are never substituted (binders, keyword variables)
    assume::Dict{String,Dict{Symbol,Bool}}
    origin::Int
    names::Dict{String,Any}           # symbol text => original Name (for the way back)
    rawfuns::Dict{String,Any}         # functions requiring vector arguments, with lexical context
    indexed::Dict{String,Any}         # generated vector-coordinate symbols => original AST
    ranges::Dict{String,Tuple{Py,Py}} # `assume, x == RealRange(a, b)`: symbol text => (a, b)
    ascending::Any                    # the expansion variable of a last `series`: terms in rising powers
    descending::Any                   # the variable of a last `collect`: terms in falling powers
end

Context() = Context(Dict{String,Any}(), Dict{String,Any}(), String[],
    Dict{String,Dict{Symbol,Bool}}(), 0, Dict{String,Any}(), Dict{String,Any}(), Dict{String,Any}(), Dict{String,Tuple{Py,Py}}(), nothing, nothing)

"""A result that is already an AST (a form SymPy would re-evaluate: `confrac`)."""
struct AstValue
    node::Any
end

is_free(ctx::Context, key) = key in ctx.free

function with_free(f, ctx::Context, keys)
    count = length(ctx.free)
    append!(ctx.free, keys)
    try
        return f()
    finally
        resize!(ctx.free, count)
    end
end

function symbol(ctx::Context, name)
    key = name_key(name)
    ctx.names[key] = get(ctx.names, key, name)
    assumptions = get(ctx.assume, key, nothing)
    if assumptions === nothing
        return sp.Symbol(key)
    end
    return sp.Symbol(key; assumptions...)
end

plain_name(text::AbstractString) = Dict{String,Any}(
    "segments" => Any[Dict{String,Any}("text" => String(text), "subscript" => false)],
    "label" => nothing)

# --------------------------------------------------------------------------------------
# AST -> SymPy
# --------------------------------------------------------------------------------------

const BUILTINS = Dict{String,Function}()

function _install_builtins!()
    empty!(BUILTINS)
    direct = ["sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "asinh",
        "acosh", "atanh", "csc", "sec", "cot", "acsc", "asec", "acot", "csch", "sech", "coth",
        "exp", "sqrt", "sign", "floor", "re", "im", "arg", "erf", "erfc"]
    for name in direct
        BUILTINS[name] = (args...) -> getproperty(sp, Symbol(name))(args...)
    end
    BUILTINS["erfc"] = (x,) -> pytruth(x.is_number) ? sp.erfc(x) : sp.Integer(1) - sp.erf(x)
    # SymPy uses (y, x), while the worksheet names the Cartesian coordinates (x, y).
    BUILTINS["atan2"] = (x, y) -> sp.atan2(y, x)
    BUILTINS["ln"] = (x,) -> sp.log(x)
    BUILTINS["abs"] = (x,) -> sp.Abs(x)
    BUILTINS["ceil"] = (x,) -> sp.ceiling(x)
    BUILTINS["conj"] = (x,) -> sp.conjugate(x)
    BUILTINS["Gamma"] = (x,) -> sp.gamma(x)
    # The worksheet's special-function spellings and argument order. Keep these
    # here, rather than relying on SymPy's differently named functions.
    BUILTINS["Γ"] = (args...) -> length(args) == 1 ? sp.gamma(args[1]) :
        length(args) == 2 ? sp.uppergamma(args[1], args[2]) : invalid("Γ takes one or two arguments")
    BUILTINS["Gamma"] = BUILTINS["Γ"]
    BUILTINS["lnΓ"] = (x,) -> sp.loggamma(x)
    BUILTINS["lnGamma"] = (x,) -> sp.loggamma(x)
    BUILTINS["Psi"] = (args...) -> length(args) == 1 ? sp.digamma(args[1]) :
        length(args) == 2 ? sp.polygamma(args[1], args[2]) : invalid("Psi takes one or two arguments")
    for (prefix, sympy_name) in (("J", "besselj"), ("Y", "bessely"),
                                 ("I", "besseli"), ("K", "besselk"))
        BUILTINS[prefix * "n"] = (n, z) -> getproperty(sp, Symbol(sympy_name))(n, z)
        scale = prefix in ("J", "Y") ? (z -> sp.exp(-sp.Abs(sp.im(z)))) :
                prefix == "I" ? (z -> sp.exp(-sp.Abs(sp.re(z)))) : (z -> sp.exp(z))
        BUILTINS[prefix * "n.sc"] = (n, z) -> getproperty(sp, Symbol(sympy_name))(n, z) * scale(z)
        for order in 0:1
            BUILTINS[prefix * string(order)] = (z,) -> getproperty(sp, Symbol(sympy_name))(sp.Integer(order), z)
            BUILTINS[prefix * string(order) * ".sc"] = (z,) -> getproperty(sp, Symbol(sympy_name))(sp.Integer(order), z) * scale(z)
        end
    end
    BUILTINS["H1"] = (n, z) -> sp.hankel1(n, z)
    BUILTINS["H2"] = (n, z) -> sp.hankel2(n, z)
    BUILTINS["H1.sc"] = (n, z) -> sp.hankel1(n, z) * sp.exp(-sp.I * z)
    BUILTINS["H2.sc"] = (n, z) -> sp.hankel2(n, z) * sp.exp(sp.I * z)
    for (name, sympy_name) in (("Ai", "airyai"), ("DAi", "airyaiprime"),
                               ("Bi", "airybi"), ("DBi", "airybiprime"))
        BUILTINS[name] = (z,) -> getproperty(sp, Symbol(sympy_name))(z)
        BUILTINS[name * ".sc"] = function (z)
            phase = sp.Rational(2, 3) * z * sp.sqrt(z)
            factor = name in ("Ai", "DAi") ? sp.exp(phase) : sp.exp(-sp.Abs(sp.re(phase)))
            return getproperty(sp, Symbol(sympy_name))(z) * factor
        end
    end
    BUILTINS["ber"] = (m, x) -> sp.re(sp.besselj(m, x * sp.exp(3 * sp.pi * sp.I / 4)))
    BUILTINS["bei"] = (m, x) -> sp.im(sp.besselj(m, x * sp.exp(3 * sp.pi * sp.I / 4)))
    BUILTINS["js"] = (m, z) -> sp.sqrt(sp.pi / (2 * z)) * sp.besselj(m + sp.Rational(1, 2), z)
    BUILTINS["ys"] = (m, z) -> sp.sqrt(sp.pi / (2 * z)) * sp.bessely(m + sp.Rational(1, 2), z)
    BUILTINS["Jac"] = (n, a, b, x) -> sp.jacobi(n, a, b, x)
    BUILTINS["ibeta"] = function (a, x, y)
        result = sp.betainc(x, y, 0, a) / sp.beta(x, y)
        all(v -> pytruth(v.is_number), (a, x, y)) ? result.evalf() : result
    end
    BUILTINS["fhyper"] = (a, b, c, x) -> sp.hyper(pylist((a, b)), pylist((c,)), x)
    BUILTINS["mhyper"] = (a, b, x) -> sp.hyper(pylist((a,)), pylist((b,)), x)
    BUILTINS["Φ"] = (x,) -> sp.Heaviside(x)
    BUILTINS["if"] = (c, x, y) -> sp.Piecewise(pytuple((x, c)), pytuple((y, sympy_true())))
    BUILTINS["δ"] = (m, n) -> sp.KroneckerDelta(m, n)
    BUILTINS["δ_ℝ"] = (t,) -> sp.DiracDelta(t)
    BUILTINS["δ_ℤ"] = (n,) -> sp.KroneckerDelta(n, sp.Integer(0))
    BUILTINS["max"] = (args...) -> sp.Max(args...)
    BUILTINS["min"] = (args...) -> sp.Min(args...)
    BUILTINS["mod"] = (a, b) -> sp.Mod(a, b)
    BUILTINS["log"] = function (x, base...)
        isempty(base) && return sp.log(x) / sp.log(sp.Integer(10))
        return sp.log(x) / sp.log(base[1])
    end
    BUILTINS["identity"] = (n,) -> sp.eye(pyconvert(Int, n))
    BUILTINS["tr"] = (m,) -> sp.trace(m)
    return nothing
end

const CONSTANTS = Dict{String,Function}(
    "π" => () -> sp.pi,
    "e" => () -> sp.E,
    "∞" => () -> sp.oo,
    "γ" => () -> sp.EulerGamma,
)

function number(text::AbstractString)
    if occursin(r"[.eE]", text)
        return sp.Float(String(text), 15)
    end
    return sp.Integer(pybuiltins.int(String(text)))
end

_is_matrix(x) = pyhasattr(x, "rows") && pyhasattr(x, "cols")

"""Whether a value is a column of matrices, which SymPy's matrices cannot hold."""
_is_nested(x) = x isa Py && pyisinstance(x, sp.Tuple)
plain(x) = _is_nested(x) ? unsupported("arithmetic on a vector of vectors: take one of them with an index") : x

"""The column matrix of some expressions: the form of every result that holds several of them."""
column(values) = sp.ImmutableMatrix(pylist([pylist([v]) for v in values]))

"""`f` of an expression, or of each element of a matrix."""
function elementwise(f, value)
    _is_matrix(value) || return f(value)
    rows, cols = pyconvert(Int, value.rows), pyconvert(Int, value.cols)
    return sp.ImmutableMatrix(pylist([pylist([f(value[i - 1, j - 1]) for j in 1:cols]) for i in 1:rows]))
end

add(a, b) = (plain(a); plain(b); _is_matrix(a) || _is_matrix(b) ? a + b : sp.Add(a, b))
mul(a, b) = (plain(a); plain(b); _is_matrix(a) || _is_matrix(b) ? a * b : sp.Mul(a, b))
neg(a) = _is_matrix(plain(a)) ? -a : sp.Mul(sp.Integer(-1), a)
sub(a, b) = add(a, neg(b))
divide(a, b) = (plain(a); _is_matrix(plain(b)) ? a * b^(-1) : _is_matrix(a) ? a / b : sp.Mul(a, sp.Pow(b, sp.Integer(-1))))
power(a, b) = _is_matrix(plain(a)) ? a^b : sp.Pow(a, b)

function tosympy(ctx::Context, e)
    kind = e["type"]
    if kind == "Num"
        return number(e["text"])
    elseif kind == "Imag"
        return sp.Mul(number(e["text"]), sp.I)
    elseif kind == "Ident"
        return identifier(ctx, e["name"])
    elseif kind == "Paren"
        return tosympy(ctx, e["expr"])
    elseif kind == "Neg"
        return neg(tosympy(ctx, e["expr"]))
    elseif kind == "Not"
        return sp.Not(tosympy(ctx, e["expr"]))
    elseif kind == "Factorial"
        return sp.factorial(tosympy(ctx, e["expr"]))
    elseif kind == "Transpose"
        v = tosympy(ctx, e["expr"])
        return _is_matrix(plain(v)) ? v.T : v
    elseif kind == "Conj"
        return sp.conjugate(tosympy(ctx, e["expr"]))
    # The real and imaginary part operators.
    elseif kind == "RealPart"
        return sp.re(tosympy(ctx, e["expr"]))
    elseif kind == "ImagPart"
        return sp.im(tosympy(ctx, e["expr"]))
    # The polar form r·e^(i·θ).
    elseif kind == "Polar"
        return mul(tosympy(ctx, e["left"]), sp.exp(mul(sp.I, tosympy(ctx, e["right"]))))
    elseif kind == "Abs"
        v = tosympy(ctx, e["expr"])
        return _is_matrix(plain(v)) ? v.det() : sp.Abs(v)
    elseif kind == "Det"
        return tosympy(ctx, e["expr"]).det()
    elseif kind in ("Add", "Sub", "Mul", "InlineDiv", "Juxt", "Div", "Pow")
        a = tosympy(ctx, e["left"])
        b = tosympy(ctx, e["right"])
        kind == "Add" && return add(a, b)
        kind == "Sub" && return sub(a, b)
        kind in ("Mul", "InlineDiv", "Juxt") && return kind == "InlineDiv" ? divide(a, b) : mul(a, b)
        kind == "Div" && return divide(a, b)
        return power(a, b)
    elseif kind in ("Eq", "Ne", "Lt", "Gt", "Le", "Ge")
        a = tosympy(ctx, e["left"])
        b = tosympy(ctx, e["right"])
        kind == "Eq" && return sp.Eq(a, b)
        kind == "Ne" && return sp.Ne(a, b)
        kind == "Lt" && return sp.Lt(a, b)
        kind == "Gt" && return sp.Gt(a, b)
        kind == "Le" && return sp.Le(a, b)
        return sp.Ge(a, b)
    elseif kind in ("And", "Or", "Xor")
        a = tosympy(ctx, e["left"])
        b = tosympy(ctx, e["right"])
        kind == "And" && return sp.And(a, b)
        kind == "Or" && return sp.Or(a, b)
        return sp.Xor(a, b)
    elseif kind == "Root"
        radicand = tosympy(ctx, e["radicand"])
        index = get(e, "index", nothing)
        index === nothing && return sp.sqrt(radicand)
        return sp.root(radicand, tosympy(ctx, index))
    elseif kind == "Call"
        return call(ctx, e)
    elseif kind == "Matrix"
        rows, cols = e["rows"], e["cols"]
        cells = [tosympy(ctx, cell) for cell in e["cells"]]
        # A matrix of equations (a system for solve) is a plain list: SymPy matrices hold expressions.
        any(cell -> pytruth(pyhasattr(cell, "is_Relational") && cell.is_Relational), cells) && return pylist(cells)
        cols == 1 && any(cell -> _is_matrix(cell) || _is_nested(cell), cells) && return sp.Tuple(cells...)
        return sp.ImmutableMatrix(pylist([pylist([cells[(i - 1) * cols + j] for j in 1:cols]) for i in 1:rows]))
    elseif kind in ("Index", "Column", "Row")
        return matrix_element(ctx, e)
    # The gradient: the column of the partial derivatives.
    elseif kind == "Gradient"
        vars = [v["name"] for v in e["vars"]]
        return with_free(ctx, [name_key(v) for v in vars]) do
            body = tosympy(ctx, e["body"])
            sp.ImmutableMatrix(pylist([pylist([sp.diff(body, symbol(ctx, v))]) for v in vars]))
        end
    elseif kind in ("Deriv", "Partial")
        get(e, "var_expr", nothing) !== nothing && unsupported("the variable of a derivative must be a name")
        var = e["var"]["name"]
        key = name_key(var)
        order = get(e, "order", nothing)
        n = order === nothing ? 1 : positive_integer(tosympy(ctx, order), "the order of a derivative")
        return with_free(ctx, [key]) do
            body = tosympy(ctx, e["body"])
            sp.diff(body, symbol(ctx, var), n)
        end
    elseif kind == "Integral"
        get(e, "domain", nothing) !== nothing && unsupported("an integral over a domain cannot be evaluated")
        var = e["var"]["name"]
        key = name_key(var)
        bounds = get(e, "bounds", nothing)
        return with_free(ctx, [key]) do
            body = tosympy(ctx, e["body"])
            x = symbol(ctx, var)
            if bounds === nothing
                sp.integrate(body, x)
            else
                lo, hi = tosympy(ctx, bounds["lo"]), tosympy(ctx, bounds["hi"])
                (_is_matrix(lo) || _is_matrix(hi)) &&
                    invalid("the limits of an integral must be scalars, not arrays")
                sp.integrate(body, pytuple((x, lo, hi)))
            end
        end
    elseif kind in ("Sum", "Prod")
        var = e["var"]["name"]
        key = name_key(var)
        bounds = get(e, "bounds", nothing)
        bounds === nothing && unsupported("a sum or product without bounds")
        return with_free(ctx, [key]) do
            body = tosympy(ctx, e["body"])
            limits = pytuple((symbol(ctx, var), tosympy(ctx, bounds["lo"]), tosympy(ctx, bounds["hi"])))
            kind == "Sum" ? sp.summation(body, limits) : sp.product(body, limits)
        end
    elseif kind == "Limit"
        var = e["var"]["name"]
        key = name_key(var)
        target = tosympy(ctx, e["target"])
        direction = get(e, "side", "both")
        dir = direction == "left" ? "-" : direction == "right" ? "+" : "+-"
        return with_free(ctx, [key]) do
            body = tosympy(ctx, e["body"])
            variable = symbol(ctx, var)
            elementwise(part -> sp.limit(part, variable, target, dir), body)
        end
    elseif kind == "PrimeDeriv"
        unsupported("a derivative function without an argument")
    elseif kind == "Placeholder"
        invalid("the expression is incomplete (an empty placeholder)")
    elseif kind == "Str"
        unsupported("a string")
    elseif kind == "Range"
        unsupported("a range")
    elseif kind == "Program"
        unsupported("a program")
    elseif kind == "JuliaCall"
        unsupported("a Julia call")
    elseif kind in ("Norm", "Vectorize", "Cross", "Conv", "CircConv", "In")
        unsupported("the $kind operator")
    end
    unsupported("the construct $kind")
end

function positive_integer(value, what)
    pytruth(value.is_Integer) && pyconvert(Int, value) >= 0 || invalid("$what must be a non-negative integer")
    return pyconvert(Int, value)
end

function matrix_element(ctx::Context, e)
    kind = e["type"]
    base = tosympy(ctx, e["base"])
    _is_matrix(base) || _is_nested(base) || unsupported("indexing a symbolic value that is not a matrix")
    function literal(index)
        value = tosympy(ctx, index)
        pytruth(value.is_Integer) || unsupported("a non-literal matrix index")
        return pyconvert(Int, value) - ctx.origin
    end
    if kind == "Index"
        indices = e["indices"]
        if length(indices) == 1
            i = literal(indices[1])
            _is_nested(base) && return base[i]
            rows, cols = pyconvert(Int, base.rows), pyconvert(Int, base.cols)
            (cols == 1 || rows == 1) || unsupported("a single index into a matrix")
            return cols == 1 ? base[i, 0] : base[0, i]
        end
        plain(base)
        return base[literal(indices[1]), literal(indices[2])]
    elseif kind == "Column"
        plain(base)
        return base.col(literal(e["index"]))
    end
    plain(base)
    return base.row(literal(e["index"]))
end

function identifier(ctx::Context, name)
    key = name_key(name)
    if !is_free(ctx, key)
        haskey(ctx.vars, key) && return ctx.vars[key]
        haskey(ctx.funs, key) || (constant = get(CONSTANTS, key, nothing); constant === nothing || return constant())
    end
    return symbol(ctx, name)
end

"""
    bind_definition!(ctx, definition)

Binds one worksheet definition in the context, in worksheet order: its body is converted
with the definitions bound before it (so a later redefinition does not change an earlier
definition's meaning). A definition that cannot be converted leaves its name free.
"""
function bind_definition!(ctx::Context, definition)
    key = name_key(definition["name"])
    params = get(definition, "params", nothing)
    keywords = Any[k for k in get(definition, "keywords", Any[])]
    delete!(ctx.vars, key)
    delete!(ctx.funs, key)
    delete!(ctx.rawfuns, key)
    captured = Context(copy(ctx.vars), copy(ctx.funs), String[], copy(ctx.assume), ctx.origin,
        ctx.names, copy(ctx.rawfuns), ctx.indexed, copy(ctx.ranges), nothing, nothing)
    try
        if params === nothing
            ctx.vars[key] = with_free(ctx, keyword_free_names(keywords, keys(ctx.vars))) do
                body = tosympy(ctx, definition["body"])
                isempty(keywords) ? body : run_keywords(ctx, body, keywords)
            end
        else
            parameters = String[name_key(p) for p in params]
            value = with_free(ctx, [parameters; keyword_free_names(keywords, keys(ctx.vars))]) do
                body = tosympy(ctx, definition["body"])
                isempty(keywords) ? body : run_keywords(ctx, body, keywords)
            end
            symbols = [symbol(ctx, p) for p in params]
            # A default value is a function of the parameters before it.
            defaults = Any[default === nothing ? nothing :
                sp.Lambda(pytuple(Tuple(symbols[1:i-1])), with_free(() -> tosympy(ctx, default), ctx, parameters[1:i-1]))
                for (i, default) in enumerate(parameter_defaults(definition))]
            ctx.funs[key] = (sp.Lambda(pytuple(Tuple(symbols)), value), length(params), defaults)
        end
    catch error
        (error isa SymbolicError || error isa PythonCall.PyException) || rethrow()
        params === nothing || (ctx.rawfuns[key] = (definition, captured))
    end
    return nothing
end

"""The default value of each parameter of a function definition (`nothing`: a required one)."""
function parameter_defaults(definition)
    defaults = get(definition, "defaults", nothing)
    defaults === nothing && return Any[nothing for _ in definition["params"]]
    return Any[default for default in defaults]
end

"""Refuses a call with fewer arguments than the required parameters or more than all of them."""
function check_arity(key, count, defaults)
    most = length(defaults)
    least = most - something(findfirst(isnothing, reverse(defaults)), most + 1) + 1
    least <= count <= most && return nothing
    expected = least == most ? "$most" : "$least to $most"
    invalid("the function $key takes $expected arguments, not $count")
end

"""The arguments of a call completed with the default values of the ones it leaves out."""
function with_defaults(key, args, defaults)
    check_arity(key, length(args), defaults)
    complete = Any[args...]
    for default in defaults[length(args)+1:end]
        push!(complete, default(complete...))
    end
    return complete
end

function arguments(ctx::Context, e)
    args = Any[]
    for arg in e["args"]
        arg["type"] == "Expr" || unsupported("an inline definition argument")
        push!(args, tosympy(ctx, arg["expr"]))
    end
    return args
end

function simple_callee(callee)
    callee["type"] == "Paren" && return simple_callee(callee["expr"])
    callee["type"] == "Ident" || return nothing
    return callee["name"]
end

function call(ctx::Context, e)
    callee = e["callee"]
    if callee["type"] == "PrimeDeriv"
        return prime_call(ctx, e)
    end
    name = simple_callee(callee)
    name === nothing && unsupported("calling an expression")
    key = name_key(name)
    if key == "Jacob" && !is_free(ctx, key) && !haskey(ctx.funs, key) && !haskey(ctx.vars, key) && !haskey(ctx.rawfuns, key)
        return jacob(ctx, e)
    end
    args = arguments(ctx, e)
    if !is_free(ctx, key)
        if haskey(ctx.funs, key)
            lambda, _, defaults = ctx.funs[key]
            return lambda(with_defaults(key, args, defaults)...)
        end
        if haskey(ctx.rawfuns, key)
            definition, captured = ctx.rawfuns[key]
            params = definition["params"]
            defaults = parameter_defaults(definition)
            check_arity(key, length(args), defaults)
            localctx = Context(copy(captured.vars), copy(captured.funs), String[], copy(captured.assume),
                captured.origin, ctx.names, copy(captured.rawfuns), ctx.indexed, copy(captured.ranges), nothing, nothing)
            for (i, param) in enumerate(params)
                localctx.vars[name_key(param)] = i <= length(args) ? args[i] : tosympy(localctx, defaults[i])
            end
            value = tosympy(localctx, definition["body"])
            keywords = get(definition, "keywords", Any[])
            return isempty(keywords) ? value : run_keywords(localctx, value, keywords)
        end
        builtin = haskey(ctx.vars, key) ? nothing : get(BUILTINS, key, nothing)
        builtin !== nothing && return builtin(args...)
    end
    return sp.Function(key)(args...)
end

# The unknown vector has no declared size in a symbolic worksheet. Infer the
# smallest size covering literal indices in the expression and referenced functions.
function jacob_extent(ctx, obj, targets, seen=Set{Any}())
    obj isa AbstractVector && return maximum((jacob_extent(ctx, x, targets, seen) for x in obj); init=0)
    obj isa AbstractDict || return 0
    extent = 0
    if get(obj, "type", "") == "Index"
        base = simple_callee(obj["base"])
        indices = obj["indices"]
        if base !== nothing && name_key(base) in targets && length(indices) == 1 && get(indices[1], "type", "") == "Num"
            index = tryparse(Int, indices[1]["text"])
            index === nothing || (extent = max(0, index - ctx.origin + 1))
        end
    elseif get(obj, "type", "") == "Call"
        name = simple_callee(obj["callee"])
        key = name === nothing ? "" : name_key(name)
        if haskey(ctx.rawfuns, key)
            definition, captured = ctx.rawfuns[key]
            # A formal parameter denotes the differentiated vector only when its
            # corresponding actual argument is that vector (possibly parenthesized).
            formals = String[]
            for (arg, param) in zip(obj["args"], definition["params"])
                arg["type"] == "Expr" || continue
                actual = simple_callee(arg["expr"])
                actual !== nothing && name_key(actual) in targets && push!(formals, name_key(param))
            end
            marker = (key, Tuple(formals))
            if !isempty(formals) && !(marker in seen)
                push!(seen, marker)
                extent = jacob_extent(captured, definition["body"], Set(formals), seen)
            end
        end
    end
    for value in values(obj)
        extent = max(extent, jacob_extent(ctx, value, targets, seen))
    end
    return extent
end

"""
`Jacob(F, [x; y])` with a vector of names: the derivatives of F with respect
to each name, a name that has a value standing for itself while F is differentiated and its value
put back in the result, as for the other symbolic derivatives.
"""
function jacob_names(ctx::Context, body, variable, args)
    cells = variable["cells"]
    (variable["rows"] == 1 || variable["cols"] == 1) && !isempty(cells) ||
        invalid("Jacob: x must be a vector")
    all(cell -> cell["type"] == "Ident", cells) ||
        invalid("Jacob: the second argument must be a variable name or a vector of names")
    keys = [name_key(cell["name"]) for cell in cells]
    allunique(keys) || invalid("Jacob: a variable is named twice")
    count = length(args) == 3 ? positive_integer(tosympy(ctx, args[3]["expr"]), "Jacob: k") : length(cells)
    count <= length(cells) || invalid("Jacob: k exceeds the length of x")
    vars, result = with_free(ctx, keys) do
        vars = [symbol(ctx, cell["name"]) for cell in cells]
        vars, tosympy(ctx, body)
    end
    _is_matrix(result) && pyconvert(Int, result.cols) == 1 && pyconvert(Int, result.rows) > 0 ||
        invalid("Jacob: the expression must be a non-empty column vector")
    result = result.jacobian(sp.ImmutableMatrix(pylist(vars[1:count])))
    values = [(vars[i], ctx.vars[keys[i]]) for i in eachindex(keys) if haskey(ctx.vars, keys[i])]
    isempty(values) || (result = result.subs(pylist([pytuple(v) for v in values]); simultaneous=true))
    return result
end

function jacob(ctx::Context, e)
    args = e["args"]
    2 <= length(args) <= 3 || invalid("Jacob takes an expression, a vector and optionally a variable count")
    all(a -> a["type"] == "Expr", args) || invalid("Jacob needs expression arguments")
    body, variable = args[1]["expr"], args[2]["expr"]
    variable["type"] == "Matrix" && return jacob_names(ctx, body, variable, args)
    variable["type"] == "Ident" || invalid("Jacob: the second argument must be a variable name or a vector of names")
    key = name_key(variable["name"])
    defined = get(ctx.vars, key, nothing)
    if defined !== nothing
        _is_matrix(defined) && pyconvert(Int, defined.cols) == 1 || invalid("Jacob: x must be a column vector")
    end
    count = if length(args) == 3
        positive_integer(tosympy(ctx, args[3]["expr"]), "Jacob: k")
    elseif defined !== nothing
        pyconvert(Int, defined.rows)
    else
        jacob_extent(ctx, body, Set([key]))
    end
    count > 0 || invalid("Jacob: the number of variables must be positive")
    defined !== nothing && count > pyconvert(Int, defined.rows) && invalid("Jacob: k exceeds the length of x")
    # Dummy names are mapped back to indexed worksheet expressions after differentiation.
    size = defined === nothing ? max(count, jacob_extent(ctx, body, Set([key]))) : pyconvert(Int, defined.rows)
    vars = Any[]
    for i in 0:size-1
        dummy = sp.Dummy("__jacob_$(length(ctx.indexed))")
        push!(vars, dummy)
        dummykey = pyconvert(String, dummy.name)
        ctx.indexed[dummykey] = node("Index"; base=variable, indices=Any[num_node(string(i + ctx.origin))])
    end
    vector = sp.ImmutableMatrix(pylist(vars))
    saved = get(ctx.vars, key, nothing)
    ctx.vars[key] = vector
    # Temporarily remove a surrounding binder for this name.
    oldfree = copy(ctx.free)
    filter!(x -> x != key, ctx.free)
    result = try
        tosympy(ctx, body)
    finally
        saved === nothing ? delete!(ctx.vars, key) : (ctx.vars[key] = saved)
        ctx.free = oldfree
    end
    _is_matrix(result) && pyconvert(Int, result.cols) == 1 && pyconvert(Int, result.rows) > 0 ||
        invalid("Jacob: the expression must be a non-empty column vector")
    result = result.jacobian(sp.ImmutableMatrix(pylist(vars[1:count])))
    if defined !== nothing
        result = result.subs(pylist([pytuple((vars[i], defined[i-1, 0])) for i in eachindex(vars)]); simultaneous=true)
    end
    return result
end

function prime_call(ctx::Context, e)
    prime = e["callee"]
    name = simple_callee(prime["function"])
    name === nothing && unsupported("a derivative of an expression that is not a function name")
    key = name_key(name)
    order = prime["order"]
    args = arguments(ctx, e)
    if haskey(ctx.funs, key)
        lambda, arity, defaults = ctx.funs[key]
        arity == 1 || (arity > 1 && defaults[2] !== nothing) || unsupported("the derivative of a function of several variables")
        variable = lambda.args[0][0]
        body = lambda(with_defaults(key, Any[variable], defaults)...)
        derived = sp.Lambda(pytuple((variable,)), sp.diff(body, variable, order))
        return derived(args...)
    end
    builtin = haskey(ctx.vars, key) ? nothing : get(BUILTINS, key, nothing)
    if builtin === nothing
        haskey(ctx.vars, key) && unsupported("the derivative of the function $key")
        # An undefined function (the unknown of a differential equation): `y′(t)` is the
        # derivative of `y(t)`, and `y′(0)` its value at 0.
        length(args) == 1 || unsupported("the derivative of a function of several variables")
        dummy = sp.Dummy("x")
        return sp.diff(sp.Function(key)(dummy), dummy, order).subs(dummy, args[1])
    end
    dummy = sp.Dummy("x")
    derived = sp.Lambda(pytuple((dummy,)), sp.diff(builtin(dummy), dummy, order))
    return derived(args...)
end

# --------------------------------------------------------------------------------------
# SymPy -> AST
# --------------------------------------------------------------------------------------

node(kind::AbstractString; pairs...) = begin
    d = Dict{String,Any}("type" => String(kind))
    for (k, v) in pairs
        d[String(k)] = v
    end
    d
end

num_node(text) = node("Num"; text=String(text))
ident_node(name) = node("Ident"; name=name)
const_ident(text) = ident_node(plain_name(text))
neg_node(x) = node("Neg"; expr=x)
binary(kind, a, b) = node(kind; left=a, right=b, split=false)
binary_plain(kind, a, b) = node(kind; left=a, right=b)
call_node(name, args) = node("Call"; callee=const_ident(name),
    args=Any[Dict{String,Any}("type" => "Expr", "expr" => a) for a in args])
"A name with one literal subscript, `δ_ℝ`."
subscript_name(base, sub) = Dict{String,Any}(
    "segments" => Any[Dict{String,Any}("text" => String(base), "subscript" => false),
        Dict{String,Any}("text" => String(sub), "subscript" => true)],
    "label" => nothing)
subscript_call_node(base, sub, args) = node("Call"; callee=ident_node(subscript_name(base, sub)),
    args=Any[Dict{String,Any}("type" => "Expr", "expr" => a) for a in args])
imag_node(text) = node("Imag"; text=String(text), symbol="i")

pyname(e) = pyconvert(String, pytype(e).__name__)
function negative_number(e)
    pyhasattr(e, "is_number") || return false
    pytruth(e.is_number) || return false
    try
        return pytruth(e.is_negative)
    catch
        return false
    end
end

function is_numeric_literal(e)
    return pytruth(e.is_Integer) || pytruth(e.is_Rational) || pytruth(e.is_Float)
end

function float_text(e)
    text = pyconvert(String, pystr(e))
    mantissa, exponent = occursin('e', text) ? split(text, 'e'; limit=2) : (text, nothing)
    if occursin('.', mantissa)
        mantissa = replace(mantissa, r"0+$" => "")
        endswith(mantissa, ".") && (mantissa *= "0")
    end
    exponent === nothing && return String(mantissa)
    exponent = replace(exponent, "+" => "")
    return string(mantissa, "e", exponent)
end

const FUNCTION_NAMES = Dict{String,String}(
    "sin" => "sin", "cos" => "cos", "tan" => "tan", "asin" => "asin", "acos" => "acos",
    "atan" => "atan", "sinh" => "sinh", "cosh" => "cosh", "tanh" => "tanh",
    "asinh" => "asinh", "acosh" => "acosh", "atanh" => "atanh", "csc" => "csc", "sec" => "sec",
    "cot" => "cot", "acsc" => "acsc", "asec" => "asec", "acot" => "acot", "csch" => "csch",
    "sech" => "sech", "coth" => "coth", "log" => "ln", "sign" => "sign", "floor" => "floor",
    "ceiling" => "ceil", "re" => "re", "im" => "im", "arg" => "arg", "erf" => "erf",
    "erfc" => "erfc", "gamma" => "Gamma", "Heaviside" => "Φ", "Max" => "max", "Min" => "min",
    "Mod" => "mod", "KroneckerDelta" => "δ",
    "uppergamma" => "Γ", "loggamma" => "lnΓ", "digamma" => "Psi",
    "besselj" => "Jn", "bessely" => "Yn", "besseli" => "In", "besselk" => "Kn",
    "hankel1" => "H1", "hankel2" => "H2",
    "airyai" => "Ai", "airyaiprime" => "DAi", "airybi" => "Bi", "airybiprime" => "DBi",
    "jacobi" => "Jac")

function name_of_symbol(ctx::Context, e)
    key = pyconvert(String, e.name)
    return get(ctx.names, key) do
        plain_name(key)
    end
end

function sympy_list(e)
    return pyconvert(Vector{Py}, pybuiltins.list(e))
end

function column_matrix(ctx, items)
    return node("Matrix"; rows=length(items), cols=1, cells=Any[to_expr(ctx, item) for item in items])
end

function integer_node(e)
    text = pyconvert(String, pystr(e))
    if startswith(text, "-")
        return neg_node(num_node(text[2:end]))
    end
    return num_node(text)
end

function to_expr(ctx::Context, e)
    e isa AstValue && return e.node
    # Plain Julia values that sneak in (a count, a string) are not SymPy objects.
    if e isa Integer
        return e < 0 ? neg_node(num_node(string(-e))) : num_node(string(e))
    end
    if pyisinstance(e, pybuiltins.list) || pyisinstance(e, pybuiltins.tuple) || pyisinstance(e, sp.Tuple)
        return column_matrix(ctx, sympy_list(e))
    end
    if _is_matrix(e)
        rows, cols = pyconvert(Int, e.rows), pyconvert(Int, e.cols)
        cells = Any[to_expr(ctx, e[i - 1, j - 1]) for i in 1:rows for j in 1:cols]
        return node("Matrix"; rows=rows, cols=cols, cells=cells)
    end
    name = pyname(e)
    if pytruth(e.is_Integer)
        return integer_node(e)
    elseif pytruth(e.is_Rational)
        p, q = pyconvert(String, pystr(e.p)), pyconvert(String, pystr(e.q))
        fraction = binary_plain("Div", num_node(lstrip(p, '-')), num_node(q))
        return startswith(p, "-") ? neg_node(fraction) : fraction
    elseif pytruth(e.is_Float)
        text = float_text(e)
        return startswith(text, "-") ? neg_node(num_node(text[2:end])) : num_node(text)
    elseif name == "Pi"
        return const_ident("π")
    elseif name == "Exp1"
        return const_ident("e")
    elseif name == "ImaginaryUnit"
        return imag_node("1")
    elseif name == "Infinity"
        return const_ident("∞")
    elseif name == "NegativeInfinity"
        return neg_node(const_ident("∞"))
    elseif name in ("ComplexInfinity", "NaN")
        return const_ident("NaN")
    elseif name == "EulerGamma"
        return const_ident("γ")
    elseif name == "BooleanTrue"
        return num_node("1")
    elseif name == "BooleanFalse"
        return num_node("0")
    elseif pytruth(e.is_Symbol)
        key = pyconvert(String, e.name)
        haskey(ctx.indexed, key) && return ctx.indexed[key]
        return ident_node(name_of_symbol(ctx, e))
    elseif pytruth(e.is_Add)
        return add_expr(ctx, e)
    elseif pytruth(e.is_Mul)
        return mul_expr(ctx, e)
    elseif pytruth(e.is_Pow)
        return pow_expr(ctx, e)
    end
    return other_expr(ctx, e, name)
end

function add_expr(ctx::Context, e)
    terms = sympy_list(e.as_ordered_terms())
    if ctx.ascending !== nothing && pytruth(e.has(ctx.ascending))
        terms = rising_terms(terms, ctx.ascending)
    elseif ctx.descending !== nothing && pytruth(e.has(ctx.descending))
        terms = falling_terms(terms, ctx.descending)
    end
    result = nothing
    for term in terms
        coeff = term.as_coeff_Mul()[0]
        negative = negative_number(coeff)
        body = negative ? to_expr(ctx, -term) : to_expr(ctx, term)
        if result === nothing
            result = negative ? neg_node(body) : body
        else
            result = negative ? binary("Sub", result, body) : binary("Add", result, body)
        end
    end
    return result
end

"""
The terms of a series in rising powers of its variable, as a series is written
; terms whose power is not a plain number keep their place after the others.
"""
rising_terms(terms, variable) = sort(terms; by=term -> something(power_of(term, variable), Inf))

"""
The terms of a collected polynomial in falling powers of its variable.
"""
falling_terms(terms, variable) = sort(terms; by=term -> -something(power_of(term, variable), -Inf))

# The plain number k of a term c·variable^k, or `nothing`.
power_of(term, variable) = try
    pyconvert(Float64, sp.N(term.as_coeff_exponent(variable)[1]))
catch
    nothing
end

function mul_expr(ctx::Context, e)
    numerator, denominator = sp.fraction(e)
    if !pytruth(denominator == sp.Integer(1))
        negative = negative_number(numerator.as_coeff_Mul()[0])
        top = to_expr(ctx, negative ? -numerator : numerator)
        fraction = binary_plain("Div", top, to_expr(ctx, denominator))
        return negative ? neg_node(fraction) : fraction
    end
    coeff, rest = e.as_coeff_Mul()
    if negative_number(coeff)
        return neg_node(to_expr(ctx, -e))
    end
    factors = sympy_list(e.as_ordered_factors())
    # A collected term has its coefficient before the power: `(a + b)·x^2`.
    if ctx.descending !== nothing
        sort!(factors; by=factor -> pytruth(factor.as_base_exp()[0] == ctx.descending))
    end
    # `3*I` is the imaginary literal `3i`.
    if length(factors) == 2 && pytruth(factors[2] == sp.I) &&
       (pytruth(factors[1].is_Integer) || pytruth(factors[1].is_Float))
        return imag_node(pyconvert(String, pystr(factors[1])))
    end
    result = nothing
    for factor in factors
        node_ = to_expr(ctx, factor)
        result = result === nothing ? node_ : binary("Mul", result, node_)
    end
    return result
end

function pow_expr(ctx::Context, e)
    base, exponent = e.args
    if pyname(base) == "Exp1"
        return binary_plain("Pow", const_ident("e"), to_expr(ctx, exponent))
    end
    if pytruth(exponent.is_Rational) && !pytruth(exponent.is_Integer)
        p, q = pyconvert(Int, exponent.p), pyconvert(Int, exponent.q)
        if p == 1 && q >= 2
            index = q == 2 ? nothing : num_node(string(q))
            return node("Root"; index=index, radicand=to_expr(ctx, base))
        end
    end
    if negative_number(exponent)
        positive = -exponent
        denominator = pytruth(positive == sp.Integer(1)) ? to_expr(ctx, base) :
                      pow_expr_parts(ctx, base, positive)
        return binary_plain("Div", num_node("1"), denominator)
    end
    return binary_plain("Pow", to_expr(ctx, base), to_expr(ctx, exponent))
end

function pow_expr_parts(ctx::Context, base, exponent)
    if pytruth(exponent.is_Rational) && !pytruth(exponent.is_Integer)
        p, q = pyconvert(Int, exponent.p), pyconvert(Int, exponent.q)
        if p == 1 && q >= 2
            index = q == 2 ? nothing : num_node(string(q))
            return node("Root"; index=index, radicand=to_expr(ctx, base))
        end
    end
    return binary_plain("Pow", to_expr(ctx, base), to_expr(ctx, exponent))
end

function ident_binder(ctx::Context, symbol_)
    return Dict{String,Any}("name" => name_of_symbol(ctx, symbol_))
end

function beta_expr(ctx::Context, a, b)
    numerator = binary_plain("Mul", generic_call(ctx, "Γ", [a]), generic_call(ctx, "Γ", [b]))
    binary_plain("Div", numerator, generic_call(ctx, "Γ", [a + b]))
end

function other_expr(ctx::Context, e, name::String)
    args = pyhasattr(e, "args") ? sympy_list(e.args) : Py[]
    if name == "Piecewise"
        return piecewise_expr(ctx, e)
    elseif name == "DiracDelta" && 1 <= length(args) <= 2
        return dirac_expr(ctx, args)
    elseif name == "Heaviside" && length(args) == 2 && pytruth(args[2] == sp.Rational(1, 2))
        # The value at zero, 1/2, is SymPy's default and the one `Φ(x)` reads back to.
        return generic_call(ctx, "Φ", [args[1]])
    elseif name == "KroneckerDelta" && length(args) == 2
        pytruth(args[2] == sp.Integer(0)) && return subscript_call_node("δ", "ℤ", Any[to_expr(ctx, args[1])])
        pytruth(args[1] == sp.Integer(0)) && return subscript_call_node("δ", "ℤ", Any[to_expr(ctx, args[2])])
        return call_node("δ", Any[to_expr(ctx, a) for a in args])
    end
    if name == "beta" && length(args) == 2
        return beta_expr(ctx, args[1], args[2])
    elseif name == "betainc" && length(args) == 4
        a, b, lo, hi = args
        upper = generic_call(ctx, "ibeta", [hi, a, b])
        difference = pytruth(lo == 0) ? upper : binary_plain("Sub", upper, generic_call(ctx, "ibeta", [lo, a, b]))
        return binary_plain("Mul", difference, beta_expr(ctx, a, b))
    elseif name == "atan2" && length(args) == 2
        return call_node("atan2", [to_expr(ctx, args[2]), to_expr(ctx, args[1])])
    elseif name == "exp" && length(args) == 1
        return binary_plain("Pow", const_ident("e"), to_expr(ctx, args[1]))
    elseif name == "Abs" && length(args) == 1
        return node("Abs"; expr=to_expr(ctx, args[1]))
    elseif name == "factorial" && length(args) == 1
        return node("Factorial"; expr=to_expr(ctx, args[1]))
    elseif name == "conjugate" && length(args) == 1
        return node("Conj"; expr=to_expr(ctx, args[1]))
    elseif name == "Equality" && length(args) == 2
        return binary_plain("Eq", to_expr(ctx, args[1]), to_expr(ctx, args[2]))
    elseif name == "Unequality" && length(args) == 2
        return binary_plain("Ne", to_expr(ctx, args[1]), to_expr(ctx, args[2]))
    elseif name == "StrictLessThan" && length(args) == 2
        return binary_plain("Lt", to_expr(ctx, args[1]), to_expr(ctx, args[2]))
    elseif name == "StrictGreaterThan" && length(args) == 2
        return binary_plain("Gt", to_expr(ctx, args[1]), to_expr(ctx, args[2]))
    elseif name == "LessThan" && length(args) == 2
        return binary_plain("Le", to_expr(ctx, args[1]), to_expr(ctx, args[2]))
    elseif name == "GreaterThan" && length(args) == 2
        return binary_plain("Ge", to_expr(ctx, args[1]), to_expr(ctx, args[2]))
    elseif name == "And" && length(args) >= 2
        return foldl((a, b) -> binary_plain("And", a, to_expr(ctx, b)), args[2:end]; init=to_expr(ctx, args[1]))
    elseif name == "Or" && length(args) >= 2
        return foldl((a, b) -> binary_plain("Or", a, to_expr(ctx, b)), args[2:end]; init=to_expr(ctx, args[1]))
    elseif name == "Not" && length(args) == 1
        return node("Not"; expr=to_expr(ctx, args[1]))
    elseif name == "Derivative"
        body = args[1]
        variable, count = pyconvert(Vector{Py}, args[2])
        order = pyconvert(Int, count)
        return node("Deriv"; var=ident_binder(ctx, variable),
            order=order == 1 ? nothing : num_node(string(order)), body=to_expr(ctx, body))
    elseif name == "Integral"
        limits = pyconvert(Vector{Py}, args[2])
        variable = limits[1]
        bounds = length(limits) == 3 ?
                 Dict{String,Any}("lo" => to_expr(ctx, limits[2]), "hi" => to_expr(ctx, limits[3])) : nothing
        return node("Integral"; var=ident_binder(ctx, variable), bounds=bounds, algorithm=nothing,
            body=to_expr(ctx, args[1]))
    elseif name in ("Sum", "Product") && length(args) == 2
        limits = pyconvert(Vector{Py}, args[2])
        length(limits) == 3 || return generic_call(ctx, name, args)
        bounds = Dict{String,Any}("lo" => to_expr(ctx, limits[2]), "hi" => to_expr(ctx, limits[3]))
        return node(name == "Sum" ? "Sum" : "Prod"; var=ident_binder(ctx, limits[1]), bounds=bounds,
            body=to_expr(ctx, args[1]))
    elseif name == "Limit" && length(args) >= 3
        direction = length(args) >= 4 ? pyconvert(String, pystr(args[4])) : "+"
        side = direction == "-" ? "left" : direction == "+-" ? "both" : "right"
        return node("Limit"; var=ident_binder(ctx, args[2]), target=to_expr(ctx, args[3]),
            side=side, body=to_expr(ctx, args[1]))
    elseif name == "hyper" && length(args) == 3
        upper = sympy_list(args[1])
        lower = sympy_list(args[2])
        if length(upper) == 2 && length(lower) == 1
            return call_node("fhyper", Any[to_expr(ctx, a) for a in (upper..., lower..., args[3])])
        elseif length(upper) == 1 && length(lower) == 1
            return call_node("mhyper", Any[to_expr(ctx, a) for a in (upper..., lower..., args[3])])
        end
    end
    if name == "polygamma" && length(args) == 2
        # polygamma(0, y) is the digamma Psi(y); a higher order is Psi(n, y).
        pytruth(args[1] == sp.Integer(0)) && return call_node("Psi", Any[to_expr(ctx, args[2])])
        return call_node("Psi", Any[to_expr(ctx, a) for a in args])
    end
    known = get(FUNCTION_NAMES, name, nothing)
    if known !== nothing
        return call_node(known, [to_expr(ctx, a) for a in args])
    end
    if pyhasattr(e, "is_Function") && pytruth(e.is_Function) && pyhasattr(e, "func")
        # An applied function (undefined `f(x)` or a SymPy function without a worksheet name).
        return generic_call(ctx, pyconvert(String, e.func.__name__), args)
    end
    return generic_call(ctx, name, args)
end

"""
SymPy's `DiracDelta(x)` is `δ_ℝ(x)`; its k-th derivative `DiracDelta(x, k)` is written as the
derivative `dᵏ/dtᵏ δ_ℝ(x)` of the variable `t` of `x`, scaled by `c⁻ᵏ` when `x = c·t + b`.
"""
function dirac_expr(ctx::Context, args)
    x = args[1]
    delta = subscript_call_node("δ", "ℝ", Any[to_expr(ctx, x)])
    order = length(args) == 2 ? pyconvert(Int, args[2]) : 0
    order == 0 && return delta
    variables = sympy_list(sp.Tuple(x.free_symbols...))
    if length(variables) == 1
        variable = variables[1]
        slope = sp.diff(x, variable)
        if pytruth(sp.diff(slope, variable) == sp.Integer(0))
            derivative = node("Deriv"; var=ident_binder(ctx, variable),
                order=order == 1 ? nothing : num_node(string(order)), body=delta)
            pytruth(slope == sp.Integer(1)) && return derivative
            return binary_plain("Mul", to_expr(ctx, sp.Pow(slope, sp.Integer(-order))), derivative)
        end
    end
    return subscript_call_node("δ", "ℝ", Any[num_node(string(order)), to_expr(ctx, x)])
end

function generic_call(ctx::Context, name::AbstractString, args)
    return call_node(name, [to_expr(ctx, a) for a in args])
end

# --------------------------------------------------------------------------------------
# Piecewise
# --------------------------------------------------------------------------------------

"""
A `Piecewise` is written with functions that take the same values when one is proved equal
(`piecewise_functions`), else as `if(c, x, y)` for two branches, else as a program with one
`if` / `else if` branch per case and `otherwise` for the last.
"""
function piecewise_expr(ctx::Context, e)
    # Cases inside a case are one list of cases.
    folded = sp.piecewise_fold(e)
    pytruth(folded.func == sp.Piecewise) && (e = folded)
    form = piecewise_functions(e)
    form === nothing || return to_expr(ctx, form)
    pairs = [(pair.args[0], pair.args[1]) for pair in sympy_list(e.args)]
    otherwise = pytruth(pairs[end][2] == sympy_true())
    if length(pairs) == 2 && otherwise
        value, condition = pairs[1]
        return call_node("if", Any[to_expr(ctx, condition), to_expr(ctx, value), to_expr(ctx, pairs[2][1])])
    end
    value_statement(v) = Any[node("ExprStmt"; expr=to_expr(ctx, v))]
    branches = Any[Dict{String,Any}("kind" => index == 1 ? "if" : "elseif", "cond" => to_expr(ctx, condition),
                                    "body" => value_statement(value))
                   for (index, (value, condition)) in enumerate(otherwise ? pairs[1:end-1] : pairs)]
    statement = Dict{String,Any}("type" => "If", "branches" => branches,
        "else" => otherwise ? value_statement(pairs[end][1]) : nothing)
    return node("Program"; body=Any[statement])
end

# SymPy's `true` and `false` (`sp.true` is not Julia syntax for them).
sympy_true() = getproperty(sp, Symbol("true"))
sympy_false() = getproperty(sp, Symbol("false"))

const ORDER_RELATIONS = ("StrictLessThan", "LessThan", "StrictGreaterThan", "GreaterThan")

"""
The `Piecewise` `e` as an expression in `sign`, `abs`, `Φ`, `max`, `min` or the Kronecker `δ`,
or `nothing`. Its conditions must compare one variable `x` with points (linear in `x`), which
must be numbers or a single symbolic point so that they can be put in order; each variable of
the conditions is tried as `x`. Candidates are
built from the branch values on the intervals between the points and accepted only when
`proves_piecewise` shows that they are equal to `e`; the shortest one is returned, if it is not
longer than `e`.
"""
function piecewise_functions(e)
    pairs = [(pair.args[0], pair.args[1]) for pair in sympy_list(e.args)]
    variables = Py[]
    for (_, condition) in pairs, symbol_ in sympy_list(condition.free_symbols)
        any(v -> pytruth(v == symbol_), variables) || push!(variables, symbol_)
    end
    for x in variables
        form = piecewise_functions(e, pairs, x)
        form === nothing || return form
    end
    return nothing
end

function piecewise_functions(e, pairs, x)
    points = Py[]
    ordered = false
    for (_, condition) in pairs
        for relation in sympy_list(condition.atoms(sp.Rel))
            point = linear_root(relation.lhs - relation.rhs, x)
            point === nothing && return nothing
            any(p -> pytruth(sp.simplify(p - point) == 0), points) || push!(points, point)
            ordered |= pyconvert(String, relation.func.__name__) in ORDER_RELATIONS
        end
    end
    isempty(points) && return nothing
    if all(p -> pytruth(p.is_number), points)
        sort!(points; by=p -> pyconvert(Float64, sp.N(p)))
    elseif length(points) > 1
        return nothing
    end
    # A point inside each interval: below the first point, between two, above the last.
    y = sp.Dummy("y"; positive=true)
    samples = Py[points[1] - y]
    for index in 1:length(points)-1
        push!(samples, (points[index] + points[index+1]) / 2)
    end
    push!(samples, points[end] + y)
    values = Py[]
    for sample in samples
        value = active_branch(pairs, x, sample)
        value === nothing && return nothing
        push!(values, value)
    end
    at_points = Py[]
    for point in points
        value = active_branch(pairs, x, point)
        value === nothing && return nothing
        value = sp.simplify(value.subs(x, point))
        pytruth(value.has(sp.nan, sp.zoo, sp.oo, -sp.oo)) && return nothing
        push!(at_points, value)
    end
    candidates = Py[]
    if ordered
        steps = values[1]
        halves = values[1]
        for (index, point) in enumerate(points)
            jump = sp.simplify(values[index+1] - values[index])
            steps = steps + jump * sp.Heaviside(x - point)
            halves = halves + jump * (1 + sp.sign(x - point)) / 2
        end
        push!(candidates, steps, absolute_values(sp.expand(halves), x))
        if length(points) == 1
            for extreme in (sp.Max, sp.Min)
                try
                    push!(candidates, extreme(values...))
                catch error
                    error isa PythonCall.PyException || rethrow()
                end
            end
        end
    elseif pytruth(x.is_integer) && all(v -> pytruth(sp.simplify(v - values[1]) == 0), values)
        # Equalities of an integer variable: one value except at the points.
        candidate = values[1]
        for (point, value) in zip(points, at_points)
            generic = sp.simplify(values[1].subs(x, point))
            pytruth(generic.has(sp.nan, sp.zoo, sp.oo, -sp.oo)) && (candidate = nothing; break)
            candidate = candidate + (value - generic) * sp.KroneckerDelta(x, point)
        end
        candidate === nothing || push!(candidates, candidate)
    end
    # A form longer than the cases themselves reads worse than `if`.
    length_of(c) = pyconvert(Int, sp.count_ops(c))
    proved = [c for c in candidates if length_of(c) <= length_of(e) &&
                                       proves_piecewise(c, x, points, samples, values, at_points)]
    isempty(proved) && return nothing
    return proved[argmin(map(length_of, proved))]
end

# The zero of `u` when `u` is linear in `x`, else `nothing`.
function linear_root(u, x)
    (pytruth(u.has(x)) && pytruth(u.is_polynomial(x)) && pytruth(sp.degree(u, x) == 1)) || return nothing
    return sp.simplify(-u.subs(x, 0) / u.diff(x))
end

# The value of the first branch whose condition holds at `x = sample`, or `nothing` when a
# condition cannot be decided there.
function active_branch(pairs, x, sample)
    for (value, condition) in pairs
        holds = sp.simplify(condition.subs(x, sample))
        pytruth(holds == sympy_true()) && return value
        pytruth(holds == sympy_false()) || return nothing
    end
    return nothing
end

# `c·sign(u)` with `c/u` free of `x` is `c/u·|u|`.
function absolute_values(expr, x)
    for atom in sympy_list(expr.atoms(sp.sign))
        u = atom.args[0]
        c = expr.coeff(atom)
        pytruth(c == 0) && continue
        k = sp.simplify(c / u)
        pytruth(k.has(x)) && continue
        expr = sp.expand(expr - c * atom) + k * sp.Abs(u)
    end
    return expr
end

"""
Whether `candidate` equals the `Piecewise` with the interval values `values` (at the points
`samples`) and the point values `at_points`. On each interval the functions of the candidate
have constant values, because the zeros of their arguments must be among `points`: they are
replaced by those values and the result must simplify to the branch. At each point the
candidate is evaluated directly.
"""
function proves_piecewise(candidate, x, points, samples, values, at_points)
    for (sample, value) in zip(samples, values)
        reduced = candidate
        for atom in sympy_list(candidate.atoms(sp.sign, sp.Abs, sp.Heaviside, sp.Max, sp.Min, sp.KroneckerDelta))
            pytruth(atom.has(x)) || continue
            replacement = settle(atom, x, sample, points)
            replacement === nothing && return false
            reduced = reduced.subs(atom, replacement)
        end
        pytruth(sp.simplify(reduced - value) == 0) || return false
    end
    for (point, value) in zip(points, at_points)
        pytruth(sp.simplify(candidate.subs(x, point) - value) == 0) || return false
    end
    return true
end

# The constant value of a function of the candidate on the interval that contains `sample`.
function settle(atom, x, sample, points)
    name = pyconvert(String, atom.func.__name__)
    arguments = sympy_list(atom.args)
    difference = name in ("Max", "Min", "KroneckerDelta") ? (length(arguments) == 2 ? arguments[1] - arguments[2] : nothing) :
                 arguments[1]
    difference === nothing && return nothing
    if pytruth(difference.has(x))
        root = linear_root(difference, x)
        (root === nothing || !any(p -> pytruth(sp.simplify(p - root) == 0), points)) && return nothing
    end
    name == "KroneckerDelta" && return pytruth(sp.simplify(difference) == 0) ? sp.Integer(1) : sp.Integer(0)
    σ = sp.sign(sp.simplify(difference.subs(x, sample)))
    (pytruth(σ == 1) || pytruth(σ == -1)) || return nothing
    name == "sign" && return σ
    name == "Abs" && return σ * difference
    name == "Heaviside" && return (1 + σ) / 2
    positive = pytruth(σ == 1)
    name == "Max" && return positive ? arguments[1] : arguments[2]
    return positive ? arguments[2] : arguments[1]
end

# --------------------------------------------------------------------------------------
# Keywords
# --------------------------------------------------------------------------------------

# Recognized keywords that have no implementation, with the reason.
const BACKLOG = Dict{String,String}(
    "cauchy" => "its meaning is not documented in the compatibility spec",
    "decomp" => "its meaning is not documented in the compatibility spec",
    "fully" => "alone it is not documented; it is implemented as a modifier of solve",
    "standard" => "its meaning is not documented in the compatibility spec",
    "using" => "its meaning is not documented in the compatibility spec")

# keyword => (default source variable, default result variable)
const TRANSFORM_KEYWORDS = Dict{String,Tuple{String,String}}(
    "laplace" => ("t", "s"), "invlaplace" => ("s", "t"),
    "fourier" => ("t", "ω"), "invfourier" => ("ω", "t"),
    "ztrans" => ("n", "z"), "invztrans" => ("z", "n"))

const VARIABLE_KEYWORDS = Set(["solve", "collect", "series", "coeffs", "parfrac", "partfrac",
    "substitute", "laplace", "invlaplace", "fourier", "invfourier", "ztrans", "invztrans",
    "confrac"])

# Words that are modifiers, never variables, in the arguments of a keyword.
const MODIFIER_WORDS = Set(["real", "complex", "fully", "sincos", "sinhcos", "exp", "ln", "log",
    "fact", "gamma", "nfact", "ofact", "parts", "power", "sin", "cos", "tan", "cot", "sinh",
    "cosh", "tanh", "coth", "asin", "acos", "atan", "acot", "sign", "signum"])

"""The text of a call's function name, or `nothing`."""
function call_name(e)
    e["type"] == "Call" || return nothing
    name = simple_callee(e["callee"])
    return name === nothing ? nothing : name_key(name)
end

"""The modifier word of an argument (`real`, `RealRange(0, 5)`), or `nothing` for any other argument."""
function modifier_of(arg)
    a = arg
    while a["type"] == "Paren"
        a = a["expr"]
    end
    if a["type"] == "Ident"
        word = name_key(a["name"])
        return word in MODIFIER_WORDS ? word : nothing
    end
    return call_name(a) == "RealRange" ? "RealRange" : nothing
end

function keyword_variable_names(keyword)
    names = String[]
    for arg in keyword["args"]
        a = arg
        while a["type"] == "Paren"
            a = a["expr"]
        end
        if a["type"] == "Matrix"
            for cell in a["cells"]
                while cell["type"] == "Paren"
                    cell = cell["expr"]
                end
                cell["type"] == "Ident" && push!(names, name_key(cell["name"]))
            end
        elseif a["type"] == "Ident" && modifier_of(a) === nothing
            push!(names, name_key(a["name"]))
        elseif a["type"] == "Eq" && a["left"]["type"] == "Ident"
            push!(names, name_key(a["left"]["name"]))
        elseif a["type"] == "Eq" && keyword_name(keyword) == "worksheet_substitute"
            substitution_names!(names, a["left"])
        elseif a["type"] == "Eq" && keyword_name(keyword) == "substitute"
            substitution_names!(names, a["left"])
            left, right = a["left"], a["right"]
            while get(left, "type", nothing) == "Paren"
                left = left["expr"]
            end
            while get(right, "type", nothing) == "Paren"
                right = right["expr"]
            end
            if get(left, "type", nothing) == "Pow" && get(left["left"], "type", nothing) == "Ident" && get(right, "type", nothing) in ("Add", "Sub")
                substitution_names!(names, a["right"])
            end
        elseif keyword_name(keyword) == "collect"
            substitution_names!(names, a)
        end
    end
    return names
end

function substitution_names!(names, value)
    if value isa AbstractDict
        if get(value, "type", nothing) == "Ident"
            push!(names, name_key(value["name"]))
        else
            for (key, child) in value
                # A function's arguments are variables; its name still resolves normally.
                get(value, "type", nothing) == "Call" && key == "callee" && continue
                substitution_names!(names, child)
            end
        end
    elseif value isa AbstractVector
        for child in value
            substitution_names!(names, child)
        end
    end
end

# The unknown functions of `dsolve, y(t)` and their variable: free names, whatever the worksheet defines.
function dsolve_names(keyword)
    names = String[]
    for arg in keyword["args"]
        a = arg
        while a["type"] == "Paren"
            a = a["expr"]
        end
        for call in (a["type"] == "Matrix" ? a["cells"] : [a])
            call["type"] == "Call" && call["callee"]["type"] == "Ident" || continue
            push!(names, name_key(call["callee"]["name"]))
            for x in call["args"]
                x["type"] == "Expr" && x["expr"]["type"] == "Ident" && push!(names, name_key(x["expr"]["name"]))
            end
        end
    end
    return names
end

"""The names `syms, a, b` keeps as symbols."""
function syms_names(keyword)
    names = String[]
    for arg in keyword["args"]
        arg["type"] == "Ident" || invalid("syms takes the names to keep as symbols")
        push!(names, name_key(arg["name"]))
    end
    isempty(names) && invalid("syms needs the names to keep as symbols")
    return names
end

"""
The names `explicit, a, b` keeps as symbols: every variable in `defined` but `a` and `b`, whose values
are put in the expression.
"""
function explicit_names(keyword, defined)
    shown = String[]
    for arg in keyword["args"]
        arg["type"] == "Ident" || invalid("explicit takes the names whose values are shown")
        push!(shown, name_key(arg["name"]))
    end
    "ALL" in shown && unsupported("the modifier `ALL` of explicit")
    return String[name for name in defined if !(name in shown)]
end

"""
The names that the keywords of an evaluation keep free: their variables, those of `syms`, and with
`explicit` the variables in `defined` that it does not list.
"""
function keyword_free_names(keywords, defined)
    names = String[]
    for keyword in keywords
        name = keyword_name(keyword)
        name in VARIABLE_KEYWORDS && append!(names, keyword_variable_names(keyword))
        name == "dsolve" && append!(names, dsolve_names(keyword))
        name == "syms" && append!(names, syms_names(keyword))
        name == "explicit" && append!(names, explicit_names(keyword, defined))
    end
    return names
end

function keyword_name(keyword)
    name = String(keyword["keyword"])
    isempty(name) && invalid("the expression is incomplete (an empty symbolic keyword)")
    return name
end

function register_assumptions!(ctx::Context, keywords)
    for keyword in keywords
        keyword_name(keyword) == "assume" || continue
        for arg in keyword["args"]
            a = arg
            while a["type"] == "Paren"
                a = a["expr"]
            end
            kind = a["type"]
            kind in ("Gt", "Lt", "Ge", "Le", "Eq") || invalid("an assumption must compare a variable with 0 or name a set (x == real)")
            left, right = a["left"], a["right"]
            left["type"] == "Ident" || invalid("an assumption is about a variable")
            key = name_key(left["name"])
            facts = get!(ctx.assume, key, Dict{Symbol,Bool}())
            if kind == "Eq" && right["type"] == "Ident"
                word = name_key(right["name"])
                if word in ("real", "integer", "positive", "negative", "nonnegative", "nonpositive",
                    "rational", "complex", "even", "odd")
                    facts[Symbol(word)] = true
                else
                    invalid("unknown assumption `$word`")
                end
            elseif kind == "Eq" && right["type"] == "Call" && call_name(right) == "RealRange"
                bounds = [arg["expr"] for arg in right["args"] if arg["type"] == "Expr"]
                length(bounds) == 2 || invalid("RealRange takes the two bounds of the range")
                lo, hi = tosympy(ctx, bounds[1]), tosympy(ctx, bounds[2])
                facts[:real] = true
                ctx.ranges[key] = (lo, hi)
                pytruth(lo.is_number) && pytruth(lo >= 0) && (facts[:nonnegative] = true)
                pytruth(hi.is_number) && pytruth(hi <= 0) && (facts[:nonpositive] = true)
            elseif right["type"] == "Num" && right["text"] in ("0", "0.0")
                kind == "Gt" && (facts[:positive] = true)
                kind == "Lt" && (facts[:negative] = true)
                kind == "Ge" && (facts[:nonnegative] = true)
                kind == "Le" && (facts[:nonpositive] = true)
                kind == "Eq" && (facts[:zero] = true)
            else
                invalid("an assumption must compare a variable with 0 or name a set (x == real)")
            end
        end
    end
end

function variable_argument(ctx::Context, arg, what)
    a = arg
    while a["type"] == "Paren"
        a = a["expr"]
    end
    a["type"] == "Ident" || invalid("$what must be a variable")
    return symbol(ctx, a["name"])
end

function free_symbols(value)
    return sympy_list(pybuiltins.sorted(value.free_symbols; key=sp.default_sort_key))
end

"""The equations of a solve: the cells of a matrix, the operands of an `And`, or the one expression."""
function equations_of(value)
    if _is_matrix(value)
        return Py[value[i - 1, j - 1] for i in 1:pyconvert(Int, value.rows) for j in 1:pyconvert(Int, value.cols)]
    elseif pyisinstance(value, pybuiltins.list)
        return sympy_list(value)
    elseif pytruth(value.func == sp.And)
        return sympy_list(value.args)
    end
    return Py[value]
end

# A condition on a derivative, `y′(0)`, is the derivative in the variable of the equation taken at
# the point, as SymPy reads initial conditions.
function condition_in(lhs, variable)
    pytruth(pyisinstance(lhs, sp.Subs)) || return lhs
    derivative = lhs.expr
    pytruth(pyisinstance(derivative, sp.Derivative)) || return lhs
    f = derivative.expr.func
    return sp.diff(f(variable), variable, derivative.derivative_count).subs(variable, lhs.point[0])
end

# `dsolve, y(t)` or `dsolve, [x(t); y(t)]`: the closed-form solution of the ordinary differential
# equations of `value`. An equation that holds the variable is a differential equation; one that
# does not is a condition (`y(0) == 1`, `y′(0) == 0`). The result is the expression of the unknown
# function (a column when there are several solutions) or the column of the unknown functions.
function dsolve_keyword(ctx::Context, value, args)
    length(args) == 1 || invalid("dsolve takes the unknown functions with their variable, as in y(t)")
    target = tosympy(ctx, args[1])
    functions = _is_matrix(target) ? equations_of(target) : Py[target]
    for f in functions
        ok = pytruth(pyhasattr(f, "func")) && pytruth(pyisinstance(f.func, sp.core.function.UndefinedFunction)) && length(f.args) == 1 &&
            pytruth(f.args[0].is_Symbol)
        ok || invalid("dsolve: name each unknown function with its variable, as in y(t)")
    end
    variable = functions[1].args[0]
    all(f -> pytruth(f.args[0] == variable), functions) ||
        invalid("dsolve: every unknown function must depend on the same variable")
    odes = Py[]
    ics = pydict()
    for equation in equations_of(value)
        pytruth(pyhasattr(equation, "is_Relational") && equation.is_Relational) && pytruth(equation.func == sp.Eq) ||
            invalid("dsolve: every equation and condition uses the bold equal sign")
        if pytruth(equation.has(variable))
            push!(odes, equation)
        else
            ics[condition_in(equation.lhs, variable)] = equation.rhs
        end
    end
    isempty(odes) && invalid("dsolve needs a differential equation in $(pyconvert(String, pystr(variable)))")
    solution = try
        sp.dsolve(length(odes) == 1 ? odes[1] : pylist(odes), length(functions) == 1 ? functions[1] : pylist(functions); ics=ics)
    catch error
        error isa PythonCall.PyException || rethrow()
        throw(SymbolicError("symbolic", "no closed-form solution found: $(pyconvert(String, pystr(error.v)))"))
    end
    solutions = pyisinstance(solution, pybuiltins.list) ? sympy_list(solution) : Py[solution]
    if length(functions) == 1
        values = Py[s.rhs for s in solutions]
        return length(values) == 1 ? values[1] : column(values)
    end
    byfunction = Dict{String,Py}(pyconvert(String, pystr(s.lhs)) => s.rhs for s in solutions)
    values = Py[]
    for f in functions
        name = pyconvert(String, pystr(f))
        haskey(byfunction, name) || throw(SymbolicError("symbolic", "no closed-form solution found for $name"))
        push!(values, byfunction[name])
    end
    return column(values)
end

function solve_keyword(ctx::Context, value, args; selected_only=false)
    parameters = Set{String}()
    if selected_only
        isempty(args) && invalid("Select a variable for Solve")
        for arg in args[2:end]
            symbol = variable_argument(ctx, arg, "a parameter of the system")
            push!(parameters, pyconvert(String, symbol.name))
        end
        args = args[1:1]
    end
    variables = Py[]
    real_only = false
    fully = false
    bounds = Tuple{Py,Py}[]
    for arg in args
        a = arg
        while a["type"] == "Paren"
            a = a["expr"]
        end
        modifier = modifier_of(a)
        if modifier == "real"
            real_only = true
        elseif modifier == "complex"
        elseif modifier == "fully"
            fully = true
        elseif modifier == "RealRange"
            range_args = [x["expr"] for x in a["args"] if x["type"] == "Expr"]
            length(range_args) == 2 || invalid("RealRange takes the two bounds of the range")
            push!(bounds, (tosympy(ctx, range_args[1]), tosympy(ctx, range_args[2])))
        elseif modifier !== nothing
            unsupported("the modifier `$modifier` of solve")
        elseif a["type"] == "Matrix"
            for cell in a["cells"]
                push!(variables, variable_argument(ctx, cell, "the unknown of solve"))
            end
        else
            push!(variables, variable_argument(ctx, a, "the unknown of solve"))
        end
    end
    equations = equations_of(value)
    isempty(equations) && invalid("solve needs at least one equation")
    if isempty(variables)
        symbols = Py[]
        for e in equations
            append!(symbols, sympy_list(e.free_symbols))
        end
        candidates = sympy_list(pybuiltins.sorted(pybuiltins.set(pylist(symbols)); key=sp.default_sort_key))
        if length(equations) == 1
            length(candidates) == 1 ||
                invalid("solve needs the unknown: the expression has $(length(candidates)) free variables")
        else
            isempty(candidates) && invalid("solve needs the unknowns of the system")
        end
        variables = candidates
    end
    if selected_only && length(equations) > 1
        # Solve the system together, then project the result onto the explicitly selected unknown.
        # Definitions in scope have already been substituted, so they do not become unknowns.
        symbols = Py[]
        for equation in equations
            append!(symbols, sympy_list(equation.free_symbols))
        end
        candidates = sympy_list(pybuiltins.sorted(pybuiltins.set(pylist(symbols)); key=sp.default_sort_key))
        push!(parameters, pyconvert(String, first(variables).name))
        append!(variables, [v for v in candidates if pyconvert(String, v.name) ∉ parameters])
    end
    # One equation in one unknown goes through the univariate solver (it knows RootOf).
    found = if length(equations) == 1 && length(variables) == 1
        sympy_list(sp.solve(equations[1], variables[1]; dict=true))
    else
        sympy_list(sp.solve(pylist(equations), pylist(variables); dict=true))
    end
    if selected_only
        found = filter(solution -> pytruth(solution.__contains__(first(variables))), found)
    end
    if isempty(found)
        unknowns = join([pyconvert(String, v.name) for v in variables], ", ")
        problem = length(equations) == 1 ? "the equation" : "the system of $(length(equations)) equations"
        throw(SymbolicError("symbolic", "No solution found for $unknowns in $problem. Check the equations and parameter values."))
    end
    rows = Vector{Py}[]
    for solution in found
        row = Py[pytruth(solution.__contains__(v)) ? solution[v] : v for v in variables]
        push!(rows, row)
    end
    # Solutions outside a RealRange or complex under the `real` modifier are dropped.
    keep(row) = all(zip(variables, row)) do (variable, v)
        ok = true
        key = pyconvert(String, variable.name)
        limits = copy(bounds)
        haskey(ctx.ranges, key) && push!(limits, ctx.ranges[key])
        if real_only || !isempty(limits)
            ok = !pyis(v.is_real, pybuiltins.False)
        end
        if ok
            for (lo, hi) in limits
                ok &= !pyis(sp.Ge(v, lo), pygetattr(sp.S, "false")) && !pyis(sp.Le(v, hi), pygetattr(sp.S, "false"))
            end
        end
        ok
    end
    rows = filter(keep, rows)
    isempty(rows) && throw(SymbolicError("symbolic", "No solution satisfies the requested assumptions or range"))
    if fully
        rows = [Py[explicit_root(v) for v in row] for row in rows]
    end
    if selected_only || length(variables) == 1
        return length(rows) == 1 ? rows[1][1] : column([row[1] for row in rows])
    end
    return sp.ImmutableMatrix(pylist([pylist(row) for row in rows]))
end

"""`fully`: roots with no closed form (`CRootOf`) become numbers."""
function explicit_root(v)
    return pytruth(v.has(sp.CRootOf)) ? v.evalf(15) : v
end

# --------------------------------------------------------------------------------------
# Transforms
# --------------------------------------------------------------------------------------

function transform_keyword(ctx::Context, value, args, name::String; automatic_target=false)
    _is_matrix(value) && unsupported("a transform of a matrix")
    source_default, target_default = TRANSFORM_KEYWORDS[name]
    free = free_symbols(value)
    names = String[pyconvert(String, s.name) for s in free]
    source = nothing
    if length(args) >= 1
        source = variable_argument(ctx, args[1], "the variable of $name")
    elseif source_default in names
        source = free[findfirst(==(source_default), names)]
    elseif length(free) == 1 && name != "ztrans"
        source = free[1]
    elseif isempty(free) || name == "ztrans"
        # Any other expression is a constant sequence: `K` gives `K·z/(z - 1)`.
        source = symbol(ctx, plain_name(source_default))
    else
        invalid("$name needs the variable: write `$name, $source_default`")
    end
    source_name = pyconvert(String, source.name)
    if automatic_target
        base = target_default
        suffix = 1
        while target_default == source_name || target_default in names
            target_default = base * string(suffix)
            suffix += 1
        end
    end
    target = length(args) >= 2 ? variable_argument(ctx, args[2], "the result variable of $name") :
             symbol(ctx, plain_name(target_default))
    target_name = pyconvert(String, target.name)
    if source_name != target_name && target_name in names
        invalid("the result variable `$target_name` of $name is a variable of the expression: " *
                "name another one (`$name, $source_name, p`)")
    end
    result = if name == "laplace"
        laplace_transform(value, source, target)
    elseif name == "invlaplace"
        inverse_laplace(value, source, target)
    elseif name == "fourier"
        fourier_transform(value, source, target)
    elseif name == "invfourier"
        inverse_fourier(value, source, target)
    elseif name == "ztrans"
        z_transform(value, source, target)
    else
        inverse_z_transform(value, source, target)
    end
    return result
end

function no_closed_form(name)
    throw(SymbolicError("symbolic", "no closed form found for the $name"))
end

function laplace_transform(value, t, s)
    result = sympy_laplace(value, t, s)
    if result === nothing
        # A step or impulse at a symbolic point c (taken as c ≥ 0): e^(-c·s) times the transform
        # of the function moved to the origin, term by term.
        result = sp.Integer(0)
        for term in sum_terms(value)
            points = step_points(term, t)
            shift = (points === nothing || isempty(points) ||
                     any(p -> !pytruth(sp.simplify(p - points[1]) == 0), points)) ? sp.Integer(0) : points[1]
            transformed = sympy_laplace(term.subs(t, t + shift), t, s)
            transformed === nothing && no_closed_form("Laplace transform")
            result = result + sp.exp(-shift * s) * transformed
        end
        return result
    end
    return result
end

function sympy_laplace(value, t, s)
    result = try
        sp.laplace_transform(value, t, s; noconds=true)
    catch error
        error isa PythonCall.PyException || rethrow()
        return nothing
    end
    if pytruth(result.has(sp.LaplaceTransform))
        # `b^t` with a numeric base (the Fibonacci closed form) transforms as `e^(t·ln b)`.
        result = try
            sp.laplace_transform(sp.expand(value.rewrite(sp.exp)), t, s; noconds=true)
        catch error
            error isa PythonCall.PyException || rethrow()
            return nothing
        end
    end
    pytruth(result.has(sp.LaplaceTransform)) && return nothing
    return result
end

function inverse_laplace(value, s, t)
    result = sp.inverse_laplace_transform(value, s, t)
    if pytruth(result.has(sp.InverseLaplaceTransform))
        # e^(-a·s)·G(s) is g(t - a)·Φ(t - a), term by term (SymPy shifts by numbers only).
        result = sp.Integer(0)
        for term in sum_terms(value)
            delay = sp.Integer(0)
            for factor in sympy_list(sp.Mul.make_args(term))
                pytruth(factor.func == sp.exp) || continue
                argument = factor.args[0]
                (pytruth(argument.is_polynomial(s)) && pytruth(sp.degree(argument, s) == 1)) || continue
                delay = delay - argument.diff(s)
            end
            rest = sp.powsimp(term * sp.exp(delay * s))
            inverse = sp.inverse_laplace_transform(rest, s, t).subs(sp.Heaviside(t), 1).subs(t, t - delay)
            # An impulse needs no step: δ(t - a)·Φ(t - a) is δ(t - a).
            for piece in sum_terms(inverse)
                result = result + (pytruth(piece.has(sp.DiracDelta)) ? piece : piece * sp.Heaviside(t - delay))
            end
        end
        pytruth(result.has(sp.InverseLaplaceTransform)) && no_closed_form("inverse Laplace transform")
    end
    # The inverse is for t > 0 (unilateral transform): the step Heaviside(t) is 1.
    return join_exponents(sp.simplify(join_exponents(result.subs(sp.Heaviside(t), 1))))
end

# e^(Re(p)·t + i·Im(p)·t), as SymPy writes an exponential with a symbol p, is e^(p·t).
function join_exponents(e)
    for power in sympy_list(e.atoms(sp.exp))
        argument = power.args[0]
        joined = argument
        for part in sympy_list(argument.atoms(sp.im))
            joined = joined.subs(part, -sp.I * (part.args[0] - sp.re(part.args[0])))
        end
        joined = sp.expand(joined)
        # The parts of 1/τ are fractions over re(τ)^2 + im(τ)^2.
        pytruth(joined.has(sp.re, sp.im)) && (joined = sp.cancel(joined))
        pytruth(joined == argument) || pytruth(joined.has(sp.re, sp.im)) ||
            (e = e.subs(power, sp.exp(joined)))
    end
    return e
end

# F(ω) = ∫ f(t) e^(-iωt) dt.
function fourier_transform(value, t, w)
    real_t = sp.Symbol(pyconvert(String, t.name); real=true)
    x = sp.Dummy("w"; real=true)
    result = fourier_of(value.subs(t, real_t), real_t, x)
    result === nothing && no_closed_form("Fourier transform")
    return tidy_transform(sift_deltas(result, x).subs(x, w))
end

# f(t) = 1/(2π) ∫ F(ω) e^(iωt) dω, that is the forward transform of F evaluated at -t, over 2π.
function inverse_fourier(value, w, t)
    real_w = sp.Symbol(pyconvert(String, w.name); real=true)
    x = sp.Dummy("t"; real=true)
    result = fourier_of(value.subs(w, real_w), real_w, x)
    result === nothing && no_closed_form("inverse Fourier transform")
    result = tidy_transform(sift_deltas(result, x).subs(x, -x) / (2 * sp.pi))
    # (1 + sign(t))/2 reads as the step Φ(t), and Φ(1 - t) + Φ(t + 1) - 1 as Φ(t + 1) - Φ(t - 1).
    if pytruth(result.has(sp.sign))
        stepped = result.replace(sp.sign, u -> 2 * sp.Heaviside(u) - 1)
        stepped = stepped.replace(sp.Heaviside,
            (u, _...) -> pytruth(u.diff(x).is_negative) ? 1 - sp.Heaviside(-u) : sp.Heaviside(u))
        stepped = tidy_transform(stepped)
        pytruth(sp.count_ops(stepped) <= sp.count_ops(result)) && (result = stepped)
    end
    return result.subs(x, t)
end

"""
Simplifies a transform with its impulses (`δ` terms) and the rest apart, so that the impulses are
not put over the denominator of the rest. `simplify` turns `sign` of a real variable into a
piecewise expression; it is kept as is.
"""
function tidy_transform(result)
    held = sp.Function("sign_")
    impulses = sp.Integer(0)
    rest = sp.Integer(0)
    for term in sympy_list(sp.Add.make_args(sp.expand(result.replace(sp.sign, held))))
        pytruth(term.has(sp.DiracDelta)) ? (impulses = impulses + term) : (rest = rest + term)
    end
    return (sp.simplify(impulses) + sp.simplify(rest)).replace(held, sp.sign)
end

"""
The Fourier transform of `f` in the real variable `t`, as a function of the real variable `w`,
or `nothing`. SymPy's `fourier_transform` (convention e^(-2πikt), so k = ω/2π) does the
integrals; the rules around it supply what it lacks: the distributional transforms (constants,
the step, `1/t`, `sign`, sines and cosines), linearity, the shift and modulation theorems and
the multiplication by powers of `t`.
"""
function fourier_of(f, t, w, depth=0)
    depth > 12 && return nothing
    shift = step_center(f, t)
    if shift !== nothing
        shifted = fourier_of(f.subs(t, t + shift), t, w, depth + 1)
        return shifted === nothing ? nothing : sp.exp(-sp.I * w * shift) * shifted
    end
    result = sympy_fourier(f, t, w)
    result === nothing || return result
    terms = sum_terms(f)
    if length(terms) > 1
        total = sp.Integer(0)
        for term in terms
            transformed = fourier_of(term, t, w, depth + 1)
            transformed === nothing && return nothing
            total = total + transformed
        end
        return total
    end
    return fourier_term(f, t, w, depth)
end

function sympy_fourier(f, t, w)
    x = sp.Dummy("k"; real=true)
    result = try
        sign_aware(x, f, t) do k
            sp.fourier_transform(f, t, k)
        end
    catch error
        error isa PythonCall.PyException || rethrow()
        return nothing
    end
    # A piecewise result has no worksheet form: the rules below give it as steps or signs.
    (pytruth(result.has(sp.FourierTransform)) || pytruth(result.has(sp.Piecewise))) && return nothing
    result = result.subs(sp.Heaviside(x), sp.Heaviside(w)).subs(sp.Heaviside(-x), sp.Heaviside(-w))
    return result.subs(x, w / (2 * sp.pi))
end

"""
The points where the steps and impulses of `f` sit (`Φ(a·t + b)` and `δ(a·t + b)` at `t = -b/a`),
when they are a fixed distance apart, give a center: the midpoint of the outermost ones. A
nonzero center is a shift to take out (`Φ(t - c) - Φ(t - c - 2)` is the rectangle
`Φ(t + 1) - Φ(t - 1)` moved to `c + 1`). `nothing` when there is no such center.
"""
function step_center(f, t)
    points = step_points(f, t)
    (points === nothing || isempty(points)) && return nothing
    offsets = Py[sp.simplify(p - points[1]) for p in points]
    all(o -> pytruth(o.is_number) && pytruth(o.is_real), offsets) || return nothing
    center = sp.simplify(points[1] + (sp.Min(offsets...) + sp.Max(offsets...)) / 2)
    pytruth(center == sp.Integer(0)) && return nothing
    return center
end

# The points `-b/a` of the steps and impulses `Φ(a·t + b)`, `δ(a·t + b)` of `f`; `nothing` when one
# of them has an argument that is not linear in `t`.
function step_points(f, t)
    points = Py[]
    for atom in sympy_list(f.atoms(sp.Heaviside, sp.DiracDelta))
        argument = atom.args[0]
        pytruth(argument.has(t)) || continue
        (pytruth(argument.is_polynomial(t)) && pytruth(sp.degree(argument, t) == 1)) || return nothing
        push!(points, sp.simplify(-argument.subs(t, 0) / argument.diff(t)))
    end
    return points
end

function fourier_term(term, t, w, depth)
    coefficient, f = term.as_independent(t; as_Add=false)
    if !pytruth(coefficient == sp.Integer(1))
        transformed = fourier_of(f, t, w, depth + 1)
        return transformed === nothing ? nothing : coefficient * transformed
    end
    pytruth(f == sp.Integer(1)) && return 2 * sp.pi * sp.DiracDelta(w)
    pytruth(f == sp.Heaviside(t)) && return sp.pi * sp.DiracDelta(w) - sp.I / w
    pytruth(f == 1 / t) && return -sp.I * sp.pi * sp.sign(w)
    # Φ(a·t) is Φ(t) for a > 0 and Φ(-t) for a < 0; f(-t) transforms to F(-ω).
    normal = f
    for atom in sympy_list(f.atoms(sp.Heaviside))
        a = sp.simplify(atom.args[0] / t)
        pytruth(a.has(t)) && continue
        pytruth(a.is_positive) && (normal = normal.subs(atom, sp.Heaviside(t)))
        pytruth(a.is_negative) && (normal = normal.subs(atom, sp.Heaviside(-t)))
    end
    pytruth(normal == f) || return fourier_of(normal, t, w, depth + 1)
    if pytruth(f.has(sp.Heaviside(-t))) && !pytruth(f.has(sp.Heaviside(t)))
        mirrored = fourier_of(f.subs(t, -t), t, w, depth + 1)
        return mirrored === nothing ? nothing : mirrored.subs(w, -w)
    end
    factors = sympy_list(sp.Mul.make_args(f))
    # e^(i·a·t)·g(t) transforms to G(ω - a).
    rate = sp.Integer(0)
    for factor in factors
        pytruth(factor.func == sp.exp) || continue
        argument = factor.args[0]
        (pytruth(argument.is_polynomial(t)) && pytruth(sp.degree(argument, t) == 1)) || continue
        rate = rate + argument.diff(t)
    end
    frequency = sp.simplify(rate / sp.I)
    if !pytruth(rate == sp.Integer(0)) && !pytruth(frequency.has(sp.I))
        transformed = fourier_of(sp.powsimp(f * sp.exp(-rate * t)), t, w, depth + 1)
        return transformed === nothing ? nothing : transformed.subs(w, w - frequency)
    end
    # t^n·g(t) transforms to iⁿ dⁿG/dωⁿ.
    for factor in factors
        base, power = factor.as_base_exp()
        (pytruth(base == t) && pytruth(power.is_Integer) && pytruth(power > 0)) || continue
        transformed = fourier_of(f / factor, t, w, depth + 1)
        return transformed === nothing ? nothing : sp.I^power * sp.diff(transformed, w, power)
    end
    # sign(u) = 2·Φ(u) - 1; sines and cosines are sums of exponentials.
    rewritten = f.replace(sp.sign, u -> 2 * sp.Heaviside(u) - 1)
    rewritten = rewritten.rewrite(sp.exp)
    pytruth(rewritten == f) && return nothing
    return fourier_of(rewritten, t, w, depth + 1)
end

"""
The terms of the sum `e` is or expands to. A single product is kept as it is: `expand` would
write `e^(-c·s)/(s + 1)` as `1/(s·e^(c·s) + e^(c·s))`, hiding the exponential factor.
"""
function sum_terms(e)
    expanded = sympy_list(sp.Add.make_args(sp.expand(e; deep=false)))
    return length(expanded) > 1 ? expanded : Py[e]
end

"""
`g(ω)·δ(ω - a)` is `g(a)·δ(ω - a)`: the product of a transform with an impulse keeps the value
at the impulse (the two steps of a rectangle leave `π·δ(ω)·(e^(iω) - e^(-iω))`, which is zero).
"""
function sift_deltas(expr, w)
    total = sp.Integer(0)
    for term in sympy_list(sp.Add.make_args(sp.expand(expr)))
        deltas = Py[d for d in sympy_list(sp.Mul.make_args(term))
                    if pytruth(d.func == sp.DiracDelta) && length(d.args) == 1 && pytruth(d.args[0].has(w)) &&
                       pytruth(d.args[0].is_polynomial(w)) && pytruth(sp.degree(d.args[0], w) == 1)]
        if length(deltas) == 1
            argument = deltas[1].args[0]
            rest = sp.simplify(term / deltas[1])
            value = sp.simplify(rest.subs(w, -argument.subs(w, 0) / argument.diff(w)))
            pytruth(value.has(sp.zoo, sp.nan, sp.oo, -sp.oo)) || (term = value * deltas[1])
        end
        total = total + term
    end
    return total
end

"""
SymPy's Fourier results hold for the sign of the transform variable they were computed with
only (it returns `e^(-2πk)` for the transform of `e^-|t|` and `0` for that of `1/(1 + i·t)`
with `k > 0`). The result for a positive symbol is computed and the symmetry of the input
extends it: an even input has an even result (`Abs` of the variable, unless the result is
already even), an odd input an odd one (`sign(x)` times it, unless it is already odd). An
input with neither symmetry is computed for a negative symbol as well, and the two results are
joined with steps when they differ.
"""
function sign_aware(compute, x, input, input_variable)
    positive = sp.Dummy("p"; positive=true)
    result = compute(positive).subs(positive, x)
    mirrored = input.subs(input_variable, -input_variable)
    reflected = result.subs(x, -x)
    if pytruth(sp.simplify(input - mirrored) == sp.Integer(0))
        pytruth(sp.simplify(result - reflected) == sp.Integer(0)) && return result
        return result.subs(x, sp.Abs(x))
    elseif pytruth(sp.simplify(input + mirrored) == sp.Integer(0))
        pytruth(sp.simplify(result + reflected) == sp.Integer(0)) && return result
        return sp.sign(x) * result.subs(x, sp.Abs(x))
    end
    negative = sp.Dummy("n"; negative=true)
    other = compute(negative).subs(negative, x)
    pytruth(sp.simplify(result - other) == sp.Integer(0)) && return result
    return result * sp.Heaviside(x) + other * sp.Heaviside(-x)
end

# F(z) = Σ_{n≥0} f(n) z^(-n). SymPy has no Z transform: the sum is evaluated term by term
# and the branch of the region of convergence is taken (|z| large enough).
function z_transform(value, n, z)
    any(d -> pytruth(d.has(n)), sympy_list(value.atoms(sp.DiracDelta))) &&
        invalid("the Dirac impulse δ_ℝ has no Z transform: the impulse of a sequence is δ_ℤ(n)")
    k = sp.Dummy("n"; integer=true, nonnegative=true)
    total = sp.Integer(0)
    # The terms with a real exponential, one sum for each: q => the sum, with q for the exponential.
    exponentials = Tuple{Py,Py,Py}[]
    for term in sequence_terms(join_exponents(value).subs(n, k), k)
        rate = real_exponential(term, k)
        if rate !== nothing
            at = findfirst(entry -> pytruth(entry[2] == rate), exponentials)
            q = at === nothing ? sp.Dummy("q") : exponentials[at][1]
            closed = z_sum(term * sp.exp(-rate * k) * q^k, k, z)
            if at === nothing
                push!(exponentials, (q, rate, closed))
            else
                exponentials[at] = (q, rate, exponentials[at][3] + closed)
            end
            continue
        end
        summed = z_sum(term, k, z)
        if pytruth(summed.has(sp.Sum))
            # cos(n), sin(n) and the hyperbolic functions sum as exponentials.
            rewritten = sp.expand(term.rewrite(sp.exp))
            if !pytruth(rewritten == term)
                summed = sp.Integer(0)
                for piece in sympy_list(sp.Add.make_args(rewritten))
                    summed = summed + z_sum(piece, k, z)
                end
            end
        end
        pytruth(summed.has(sp.Sum)) && no_closed_form("Z transform")
        total = total + summed
    end
    total = sp.simplify(total)
    pytruth(total.has(sp.exp)) && (total = trigonometric_fraction(total, z))
    # Simplified one at a time, as rational functions: on a sum of several exponentials
    # `simplify` does not end.
    for (q, rate, closed) in exponentials
        total = total + sp.factor(closed).subs(q, sp.exp(rate))
    end
    return total
end

# The terms of an expanded sequence. Each exponential is a symbol meanwhile: `expand` multiplies
# e^(-a·k)/(b + c) out to 1/(b·e^(a·k) + c·e^(a·k)), which has no such term.
function sequence_terms(value, k)
    rates = Pair{Py,Py}[]
    for power in sympy_list(value.atoms(sp.exp))
        argument = power.args[0]
        (pytruth(argument.is_polynomial(k)) && pytruth(sp.degree(argument, k) == 1)) || continue
        rate = argument.diff(k)
        q = sp.Dummy("q")
        push!(rates, q => sp.exp(rate))
        value = value.subs(power, sp.exp(sp.expand(argument - rate * k)) * q^k)
    end
    terms = sympy_list(sp.Add.make_args(sp.expand(value)))
    for (q, base) in rates
        terms = Py[term.subs(q, base) for term in terms]
    end
    return terms
end

# The rate a of a term c·k^m·e^(a·k) with a real form (no imaginary unit), or `nothing`.
function real_exponential(term, k)
    rate = sp.Integer(0)
    for factor in sympy_list(sp.Mul.make_args(term))
        pytruth(factor.has(k)) || continue
        if pytruth(factor.func == sp.exp)
            argument = factor.args[0]
            (pytruth(argument.is_polynomial(k)) && pytruth(sp.degree(argument, k) == 1)) || return nothing
            pytruth(argument.has(sp.I)) && return nothing
            rate = rate + argument.diff(k)
        else
            base, exponent = factor.as_base_exp()
            (pytruth(base == k) && pytruth(exponent.is_Integer) && pytruth(exponent > 0)) ||
                pytruth(factor.func == sp.Heaviside) || return nothing
        end
    end
    return pytruth(rate == sp.Integer(0)) ? nothing : rate
end

# A rational function of z with coefficients in e^(i·a) (the transform of cos(a·n)) is written
# with a monic denominator and its coefficients as cosines and sines, when that is shorter.
function trigonometric_fraction(e, z)
    numerator, denominator = sp.fraction(sp.cancel(sp.together(e)))
    pytruth(denominator.is_polynomial(z)) && pytruth(sp.degree(denominator, z) > 0) || return e
    leading = sp.Poly(denominator, z).LC()
    tidy(part) = sp.collect(sp.simplify(sp.expand(part / leading).rewrite(sp.cos)), z)
    candidate = tidy(numerator) / tidy(denominator)
    return pytruth(sp.count_ops(candidate) < sp.count_ops(e)) ? candidate : e
end

# Σ_{k≥0} term·z^(-k). A step Φ(k - c) is 1 from k = c on (the step of a sequence is 1 at 0; a
# symbolic c is taken as c ≥ 0): the sum starts there.
function z_sum(term, k, z)
    start = sp.Integer(0)
    for factor in sympy_list(sp.Mul.make_args(term))
        pytruth(factor.func == sp.Heaviside) || continue
        argument = factor.args[0]
        (pytruth(argument.is_polynomial(k)) && pytruth(argument.diff(k) == 1)) || continue
        point = -argument.subs(k, 0)
        start = pytruth(point.is_number) ? sp.Max(start, sp.ceiling(point)) :
                pytruth(start == sp.Integer(0)) ? point : sp.Max(start, point)
        term = term / factor
    end
    closed = power_sum(term, k, z, start)
    closed === nothing || return closed
    # e^(α·k) is q^k for a symbol q: SymPy sums q^k z^(-k) but not (e^i/z)^k.
    bases = Pair{Py,Py}[]
    for factor in sympy_list(sp.Mul.make_args(term))
        pytruth(factor.func == sp.exp) || continue
        argument = factor.args[0]
        (pytruth(argument.is_polynomial(k)) && pytruth(sp.degree(argument, k) == 1)) || continue
        q = sp.Dummy("q")
        rate = argument.diff(k)
        push!(bases, q => sp.exp(rate))
        term = term / factor * sp.exp(argument - rate * k) * q^k
    end
    summed = sp.piecewise_fold(sp.summation(term * z^(-k), pytuple((k, start, sp.oo))))
    if pytruth(summed.func == sp.Piecewise)
        summed = summed.args[0][0]
    end
    for (q, base) in bases
        summed = summed.subs(q, base)
    end
    return summed
end

# Σ_{k≥start} c·k^m·r^k·z^(-k), for a whole m ≥ 0 and a ratio r free of k, or `nothing` for another
# term. With k = start + j the sum is x^start·Σ_{j≥0} (start + j)^m·x^j at x = r/z, and each
# Σ j^i·x^j is 1/(1 - x) after i times the operator x·d/dx.
function power_sum(term, k, z, start)
    coefficient, ratio, power = sp.Integer(1), sp.Integer(1), 0
    for factor in sympy_list(sp.Mul.make_args(term))
        if !pytruth(factor.has(k))
            coefficient = coefficient * factor
            continue
        end
        base, exponent = factor.as_base_exp()
        if pytruth(base == k) && pytruth(exponent.is_Integer) && pytruth(exponent > 0)
            power += pyconvert(Int, exponent)
        elseif !pytruth(base.has(k)) && pytruth(exponent.is_polynomial(k)) &&
               pytruth(sp.degree(exponent, k) == 1)
            slope = exponent.diff(k)
            ratio = ratio * base^slope
            coefficient = coefficient * base^(exponent - slope * k)
        else
            return nothing
        end
    end
    x = sp.Dummy("x")
    moment = 1 / (1 - x)                # Σ_{j≥0} j^i·x^j, from i = 0
    total = sp.Integer(0)
    for i in 0:power
        total = total + binomial(power, i) * start^(power - i) * moment
        i == power || (moment = sp.factor(x * sp.diff(moment, x)))
    end
    # z^(-start) is written out: SymPy keeps (1/z)^c apart from z^(-c) for a symbol c.
    return coefficient * ratio^start * z^(-start) * sp.factor(total).subs(x, ratio / z)
end

# f(n) from the poles of F(z)/z (causal sequences): c/(z-p)^m terms give
# binomial p^(n-m+1), poles at the origin give Kronecker deltas.
function inverse_z_transform(value, z, n)
    h = sp.cancel(value / z)
    numerator, denominator = sp.fraction(h)
    (pytruth(numerator.is_polynomial(z)) && pytruth(denominator.is_polynomial(z))) ||
        unsupported("the inverse Z transform of an expression that is not rational in $(pyconvert(String, z.name))")
    quotient, remainder = sp.div(numerator, denominator, z)
    pytruth(quotient == sp.Integer(0)) ||
        unsupported("the inverse Z transform of a non-causal transform (a polynomial part in z)")
    poly = sp.Poly(denominator, z)
    degree = pyconvert(Int, poly.degree())
    degree >= 1 || no_closed_form("inverse Z transform")
    roots = sp.roots(poly)
    multiplicities = [(p, pyconvert(Int, roots[p])) for p in sympy_list(roots.keys())]
    sum(last, multiplicities) == degree ||
        unsupported("the inverse Z transform when the poles have no closed form")
    leading = poly.LC()
    result = sp.Integer(0)
    for (index, (p, m)) in enumerate(multiplicities)
        others = leading
        for (j, (q, mq)) in enumerate(multiplicities)
            j == index || (others = others * (z - q)^mq)
        end
        g = remainder / others
        for k in 1:m
            coefficient = sp.simplify(sp.diff(g, z, m - k).subs(z, p) / sp.factorial(m - k))
            if pytruth(p == sp.Integer(0))
                result = result + coefficient * sp.KroneckerDelta(n, k - 1)
            else
                result = result + coefficient * sp.expand_func(sp.binomial(n, k - 1)) * p^(n - k + 1)
            end
        end
    end
    return result
end

# --------------------------------------------------------------------------------------
# rewrite, combine, confrac, rectangular
# --------------------------------------------------------------------------------------

function modifier_words(args)
    words = String[]
    for arg in args
        a = arg
        while a["type"] == "Paren"
            a = a["expr"]
        end
        word = modifier_of(a)
        if word === nothing && a["type"] == "Ident"
            word = name_key(a["name"])
        end
        word === nothing && invalid("expected a modifier word, not an expression")
        push!(words, word)
    end
    return words
end

const REWRITE_TARGETS = Dict{String,Function}(
    "sin" => () -> sp.sin, "cos" => () -> sp.cos, "tan" => () -> sp.tan, "cot" => () -> sp.cot,
    "sinh" => () -> sp.sinh, "cosh" => () -> sp.cosh, "tanh" => () -> sp.tanh,
    "coth" => () -> sp.coth, "asin" => () -> sp.asin, "acos" => () -> sp.acos,
    "atan" => () -> sp.atan, "acot" => () -> sp.acot, "exp" => () -> sp.exp,
    "ln" => () -> sp.log, "log" => () -> sp.log, "gamma" => () -> sp.gamma,
    "fact" => () -> sp.factorial, "nfact" => () -> sp.factorial, "ofact" => () -> sp.factorial,
    "sign" => () -> sp.sign, "signum" => () -> sp.sign)

function rewrite_keyword(ctx::Context, value, args)
    isempty(args) && invalid("rewrite needs a modifier (sin, cos, exp, ln, sincos, ...)")
    for word in modifier_words(args)
        if word == "sincos"
            value = value.replace(sp.tan, Py(x -> sp.sin(x) / sp.cos(x))).
                    replace(sp.cot, Py(x -> sp.cos(x) / sp.sin(x))).
                    replace(sp.sec, Py(x -> 1 / sp.cos(x))).
                    replace(sp.csc, Py(x -> 1 / sp.sin(x)))
        elseif word == "sinhcos"
            value = value.replace(sp.tanh, Py(x -> sp.sinh(x) / sp.cosh(x))).
                    replace(sp.coth, Py(x -> sp.cosh(x) / sp.sinh(x))).
                    replace(sp.sech, Py(x -> 1 / sp.cosh(x))).
                    replace(sp.csch, Py(x -> 1 / sp.sinh(x)))
        elseif haskey(REWRITE_TARGETS, word)
            value = value.rewrite(REWRITE_TARGETS[word]())
        else
            unsupported("the modifier `$word` of rewrite")
        end
    end
    return value
end

function combine_keyword(ctx::Context, value, args)
    words = modifier_words(args)
    isempty(words) && return sp.together(value)
    for word in words
        value = if word in ("parts", "power")
            word == "power" ? sp.powsimp(value) : sp.together(value)
        elseif word == "exp"
            sp.powsimp(value; combine="exp")
        elseif word in ("ln", "log")
            sp.logcombine(value; force=true)
        elseif word in ("sin", "cos", "sincos")
            pyimport("sympy.simplify.fu").TR8(value)
        elseif word in ("fact", "gamma", "nfact", "ofact")
            sp.combsimp(value)
        else
            unsupported("the modifier `$word` of combine")
        end
    end
    return value
end

function confrac_keyword(ctx::Context, value, args)
    count = nothing
    variable = nothing
    for arg in args
        a = arg
        while a["type"] == "Paren"
            a = a["expr"]
        end
        if a["type"] == "Num"
            count = parse(Int, a["text"])
            count >= 1 || invalid("the number of terms of confrac must be at least 1")
        else
            variable = variable_argument(ctx, a, "the variable of confrac")
        end
    end
    terms = Py[]
    if pytruth(value.is_Rational)
        append!(terms, sympy_list(sp.continued_fraction(value)))
        count === nothing || (terms = terms[1:min(count, length(terms))])
    elseif pytruth(value.is_number)
        limit = count === nothing ? 6 : count
        iterator = sp.continued_fraction_iterator(value)
        for _ in 1:limit
            push!(terms, pybuiltins.next(iterator))
        end
    else
        if variable === nothing
            free = free_symbols(value)
            length(free) == 1 || invalid("confrac needs the variable of the rational function")
            variable = free[1]
        end
        numerator, denominator = sp.fraction(sp.cancel(sp.together(value)))
        limit = count === nothing ? 12 : count
        while length(terms) < limit
            quotient, remainder = sp.div(numerator, denominator, variable)
            push!(terms, quotient)
            pytruth(remainder == sp.Integer(0)) && break
            numerator, denominator = denominator, remainder
        end
    end
    terms = Py[sp.sympify(term) for term in terms]
    node = to_expr(ctx, terms[end])
    for term in reverse(terms[1:end - 1])
        node = binary("Add", to_expr(ctx, term), binary_plain("Div", num_node("1"), node))
    end
    return AstValue(node)
end

function rectangular_keyword(ctx::Context, value, args)
    isempty(args) || invalid("rectangular takes no arguments")
    # The variables are taken as real: e^(i·x) is cos(x) + i·sin(x), not written with
    # re(x) and im(x).
    to_real = Pair{Py,Py}[]
    back = Pair{Py,Py}[]
    for symbol in free_symbols(value)
        pyis(symbol.is_real, pybuiltins.True) && continue
        real = sp.Dummy(symbol.name; real=true)
        push!(to_real, symbol => real)
        push!(back, real => symbol)
    end
    result = sp.expand_complex(value.subs(pylist([pytuple((a, b)) for (a, b) in to_real])))
    return isempty(back) ? result : result.subs(pylist([pytuple((a, b)) for (a, b) in back]))
end

function series_keyword(ctx::Context, value, args)
    if isempty(args)
        # No argument: about 0 in the only free variable, as solve without a variable
        # (`1/(1 - x) →[series]`).
        free = free_symbols(value)
        length(free) == 1 || invalid("series needs the expansion variable")
        ctx.ascending = free[1]
        return sp.series(value, free[1], sp.Integer(0), 6).removeO()
    end
    first = args[1]
    point = sp.Integer(0)
    variable = nothing
    while first["type"] == "Paren"
        first = first["expr"]
    end
    if first["type"] == "Eq"
        variable = variable_argument(ctx, first["left"], "the expansion variable")
        point = with_free(ctx, keyword_variable_names(Dict("args" => [first]))) do
            tosympy(ctx, first["right"])
        end
    else
        variable = variable_argument(ctx, first, "the expansion variable")
    end
    order = 6
    if length(args) >= 2
        order = positive_integer(tosympy(ctx, args[2]), "the order of a series")
        order >= 1 || invalid("the order of a series must be at least 1")
    end
    ctx.ascending = variable
    return sp.series(value, variable, point, order).removeO()
end

function substitute_keyword(ctx::Context, value, args; rule=algebraic_substitute)
    length(args) >= 1 || invalid("substitute needs `x == value`")
    for arg in args
        a = arg
        while a["type"] == "Paren"
            a = a["expr"]
        end
        a["type"] == "Eq" || invalid("substitute needs `x == value`")
        variable = tosympy(ctx, a["left"])
        replacement = tosympy(ctx, a["right"])
        # A system of equations is a list.
        value = pyisinstance(value, pybuiltins.list) ?
                pylist([rule(part, variable, replacement) for part in value]) :
                rule(value, variable, replacement)
    end
    return value
end

function collect_keyword(ctx::Context, value, args)
    length(args) == 1 || invalid("collect needs one expression")
    arg = first(args)
    while arg["type"] == "Paren"
        arg = arg["expr"]
    end
    arg["type"] == "Ident" || return algebraic_collect(value, tosympy(ctx, arg))
    variable = variable_argument(ctx, args[1], "the variable of collect")
    collected = collect_powers(value, variable)
    if collected !== nothing
        ctx.descending = variable
        return collected
    end
    numerator, denominator = sp.fraction(sp.together(value))
    # `together` takes e^(-a) for a fraction: without the variable below the line there is none.
    pytruth(denominator.has(variable)) || return sp.collect(sp.expand(value), variable)
    return sp.collect(sp.expand(numerator), variable) / denominator
end

"""
A polynomial or a fraction of polynomials in `x`, with one term for each power of `x`: a sum, or
one fraction whose numerator and denominator are both collected and have no common factor. Any
other expression gives `nothing`.
"""
function collect_powers(value, x)
    parts = polynomial_parts(value, x)
    parts === nothing && return nothing
    sums = [sum(coefficient * x^power for (power, coefficient) in part) for part in parts]
    return length(sums) == 1 ? sums[1] : sums[1] / sums[2]
end

"""
The coefficients of a polynomial in `x`, or of the numerator and of the denominator of a fraction
of polynomials: one or two lists of `power => coefficient`, highest power first. Any other
expression gives `nothing`.
"""
function polynomial_parts(value, x)
    pytruth(value.has(x)) && !pytruth(value.is_Relational) || return nothing
    value, symbols = constant_powers(value, x)
    numerator, denominator = sp.fraction(sp.together(value))
    pytruth(numerator.is_polynomial(x)) && pytruth(denominator.is_polynomial(x)) || return nothing
    # Decimals have no exact common factor to look for.
    if pytruth(denominator.has(x)) && !pytruth(value.has(sp.Float))
        value = sp.cancel(numerator / denominator)
        numerator, denominator = sp.fraction(value)
    end
    pytruth(denominator.has(x)) || return [coefficients(value, x, symbols)]
    if pytruth(sp.Poly(denominator, x).LC().could_extract_minus_sign())
        numerator, denominator = -numerator, -denominator
    end
    return [coefficients(numerator, x, symbols), coefficients(denominator, x, symbols)]
end

# Each coefficient has its common factors taken out.
function coefficients(polynomial, x, symbols)
    return map(sympy_list(sp.Poly(sp.expand(polynomial), x).terms())) do term
        coefficient = sp.factor_terms(sp.expand(term[1]))
        for (symbol, power) in symbols
            coefficient = coefficient.subs(symbol, power)
        end
        pyconvert(Int, term[0][0]) => coefficient
    end
end

"""
The expression with a symbol in place of each power that does not contain `x` and has a symbolic
exponent, and the pairs to put them back. SymPy takes `e^(-a)` for the fraction `1/e^a`, and would
give a polynomial the denominator `e^a`. Exponentials whose exponents are multiples of each other
are powers of one symbol, so that common factors are found.
"""
function constant_powers(value, x)
    written = [power => sp.exp(sp.expand(power.args[0])) for power in sympy_list(value.atoms(sp.exp)) if !pytruth(power.has(x))]
    value = sp.expand_power_exp(value.xreplace(pydict(written)))
    symbols = Pair{Py,Py}[]
    groups = Tuple{Py,Vector{Pair{Py,Rational{Int}}}}[]     # an exponent, and each exponential with its multiple
    for power in sympy_list(value.atoms(sp.exp, sp.Pow))
        pytruth(power.has(x)) && continue
        if pytruth(power.func == sp.exp)
            exponent = power.args[0]
            placed = false
            for (unit, members) in groups
                ratio = sp.cancel(exponent / unit)
                pytruth(ratio.is_Rational) || continue
                push!(members, power => pyconvert(Int, ratio.p) // pyconvert(Int, ratio.q))
                placed = true
                break
            end
            placed || push!(groups, (exponent, [power => 1 // 1]))
        elseif !pytruth(power.exp.is_number)
            symbol = sp.Dummy("c")
            push!(symbols, symbol => power)
        end
    end
    replaced = Pair{Py,Py}[power => symbol for (symbol, power) in symbols]
    for (unit, members) in groups
        multiples = last.(members)
        # The step has the sign of most of the exponents: e^(-a) and e^(-2·a) are q and q^2.
        step = gcd(multiples...) * (count(<(0), multiples) > length(multiples) / 2 ? -1 : 1)
        symbol = sp.Dummy("q")
        push!(symbols, symbol => sp.exp(unit * sp.Rational(numerator(step), denominator(step))))
        for (power, multiple) in members
            push!(replaced, power => symbol^Int(multiple / step))
        end
    end
    return value.xreplace(pydict(replaced)), symbols
end

function float_keyword(ctx::Context, value, args)
    digits = 15
    if !isempty(args)
        digits = positive_integer(tosympy(ctx, args[1]), "the number of digits")
        digits >= 1 || invalid("the number of digits must be at least 1")
    end
    return _is_matrix(value) ? value.evalf(digits) : sp.N(value, digits)
end

function coeffs_keyword(ctx::Context, value, args)
    length(args) == 1 || invalid("coeffs needs one variable")
    _is_matrix(value) && unsupported("coeffs of a matrix")
    variable = variable_argument(ctx, args[1], "the variable of coeffs")
    parts = pytruth(value.is_polynomial(variable)) ? nothing : polynomial_parts(value, variable)
    if parts !== nothing
        columns = map(parts) do part
            values = Dict(part)
            column([get(values, power, sp.Integer(0)) for power in 0:first(part)[1]])
        end
        # A fraction gives the column of the numerator and the one of the denominator.
        return length(columns) == 1 ? columns[1] : sp.Tuple(columns...)
    end
    polynomial = sp.Poly(value, variable)
    descending = sympy_list(polynomial.all_coeffs())
    return column(reverse(descending))
end

function parfrac_keyword(ctx::Context, value, args)
    isempty(args) && return sp.apart(value)
    return sp.apart(value, variable_argument(ctx, args[1], "the variable of parfrac"))
end

function factor_keyword(ctx::Context, value, args)
    words = modifier_words(args)
    for word in words
        word == "complex" || unsupported("the modifier `$word` of factor")
    end
    return isempty(words) ? sp.factor(value) : sp.factor(value; extension=sp.I)
end

function run_keywords(ctx::Context, value, keywords)
    for keyword in keywords
        if _is_nested(value)
            value = sp.Tuple([run_keywords(ctx, part, [keyword]) for part in sympy_list(value)]...)
            continue
        end
        name = keyword_name(keyword)
        args = keyword["args"]
        value isa AstValue && invalid("no keyword can follow confrac: its result is a fixed form")
        # Only a series that is not transformed further is written in rising powers (`float` keeps it).
        name in ("float", "assume", "syms", "explicit") || (ctx.ascending = ctx.descending = nothing)
        value = if name == "simplify"
            sp.simplify(value)
        elseif name == "expand"
            sp.expand(value)
        elseif name == "factor"
            elementwise(part -> factor_keyword(ctx, part, args), value)
        elseif name == "solve" || name == "worksheet_solve_for"
            solve_keyword(ctx, value, args; selected_only=name == "worksheet_solve_for")
        elseif name == "dsolve"
            dsolve_keyword(ctx, value, args)
        elseif name == "substitute"
            substitute_keyword(ctx, value, args)
        elseif name == "worksheet_substitute"
            substitute_keyword(ctx, value, args; rule=algebraic_replace)
        elseif name == "series"
            elementwise(part -> series_keyword(ctx, part, args), value)
        elseif name == "collect"
            elementwise(part -> collect_keyword(ctx, part, args), value)
        elseif name == "float"
            float_keyword(ctx, value, args)
        elseif haskey(TRANSFORM_KEYWORDS, name)
            transform_keyword(ctx, value, args, name)
        elseif startswith(name, "worksheet_") && haskey(TRANSFORM_KEYWORDS, chopprefix(name, "worksheet_"))
            transform_keyword(ctx, value, args, String(chopprefix(name, "worksheet_")); automatic_target=true)
        elseif name == "rewrite"
            elementwise(part -> rewrite_keyword(ctx, part, args), value)
        elseif name == "combine"
            elementwise(part -> combine_keyword(ctx, part, args), value)
        elseif name == "confrac"
            _is_matrix(value) && unsupported("confrac of a matrix")
            confrac_keyword(ctx, value, args)
        elseif name == "rectangular"
            elementwise(part -> rectangular_keyword(ctx, part, args), value)
        elseif name in ("assume", "syms", "explicit")
            value
        elseif name == "coeffs"
            coeffs_keyword(ctx, value, args)
        elseif name in ("parfrac", "partfrac")
            elementwise(part -> parfrac_keyword(ctx, part, args), value)
        elseif haskey(BACKLOG, name)
            throw(SymbolicError("unsupported", "the keyword `$name` is not supported: $(BACKLOG[name])"))
        else
            throw(SymbolicError("unknown_keyword", "unknown keyword `$name`"))
        end
    end
    return value
end

# --------------------------------------------------------------------------------------
# Entry point
# --------------------------------------------------------------------------------------

function build_context(request)
    ctx = Context()
    ctx.origin = Int(get(request, "origin", 0))
    for name in get(request, "free", Any[])
        push!(ctx.free, name_key(name))
    end
    return ctx
end

function error_result(category, message)
    return Dict{String,Any}("status" => "error",
        "error" => Dict{String,Any}("category" => category, "message" => message))
end

function python_message(error)
    try
        kind = pyconvert(String, error.t.__name__)
        detail = pyconvert(String, pystr(error.v))
        return isempty(detail) ? kind : "$kind: $detail"
    catch
        return "SymPy failed"
    end
end

"""
    evaluate(request) -> result

`request` is the plain-data form of the `symbolic` request.
Returns the `{status, value | error}` result.
"""
function evaluate(request)
    ctx = build_context(request)
    keywords = Any[k for k in get(request, "keywords", Any[])]
    try
        register_assumptions!(ctx, keywords)
        definitions = get(request, "definitions", Any[])
        variables = [name_key(d["name"]) for d in definitions if get(d, "params", nothing) === nothing]
        append!(ctx.free, keyword_free_names(keywords, variables))
        for definition in definitions
            bind_definition!(ctx, definition)
        end
        value = tosympy(ctx, request["expr"])
        value = run_keywords(ctx, value, keywords)
        expr = to_expr(ctx, value)
        return Dict{String,Any}("status" => "ok",
            "value" => Dict{String,Any}("type" => "symbolic", "expr" => expr))
    catch error
        error isa InterruptException && rethrow()
        if error isa SymbolicError
            return error_result(error.category, error.message)
        elseif error isa PythonCall.PyException
            return error_result("symbolic", python_message(error))
        end
        return error_result("symbolic", "internal error: " * sprint(showerror, error))
    end
end

"""Whether two expressions (AST) are mathematically equal: `simplify(a - b) == 0`."""
function equivalent(a, b)
    ctx = Context()
    difference = sp.simplify(tosympy(ctx, a) - tosympy(ctx, b))
    return pytruth(difference == sp.Integer(0))
end

"""A few representative operations, so the first request does not pay for SymPy's lazy imports."""
function warm_up!()
    ctx = Context()
    x = sp.Symbol("x")
    expression = sp.sin(x)^2 * x
    sp.simplify(sp.diff(expression, x))
    sp.solve(x^2 - 5x + 6, x)
    sp.integrate(expression, x)
    sp.series(sp.exp(x), x, 0, 4)
    sp.limit(sp.sin(x) / x, x, 0)
    sp.factor(x^4 - 1)
    to_expr(ctx, sp.diff(expression, x))
    # Whole requests of the usual shapes, so the Julia code of the request path (AST to SymPy,
    # the keywords, SymPy to AST) is compiled before the first region asks for it.
    for request in _warm_up_requests()
        try
            evaluate(request)
        catch
        end
    end
    return nothing
end

function _warm_up_requests()
    name(text) = Dict{String,Any}("segments" => Any[Dict{String,Any}("text" => text, "subscript" => false)], "label" => nothing)
    var(text) = Dict{String,Any}("type" => "Ident", "name" => name(text))
    num(text) = Dict{String,Any}("type" => "Num", "text" => text)
    bin(kind, a, b) = Dict{String,Any}("type" => kind, "left" => a, "right" => b, "split" => false)
    call(f, args...) = Dict{String,Any}("type" => "Call", "callee" => var(f),
        "args" => Any[Dict{String,Any}("type" => "Expr", "expr" => a) for a in args])
    keyword(k, args...) = Dict{String,Any}("keyword" => k, "args" => Any[args...])
    request(e, keywords...; definitions=Any[]) =
        Dict{String,Any}("expr" => e, "keywords" => Any[keywords...], "definitions" => definitions)
    x = var("x")
    poly = bin("Sub", bin("Add", bin("Pow", x, num("2")), bin("Mul", num("3"), x)), num("4"))
    trig = bin("Mul", call("sin", x), bin("Div", num("1"), bin("Add", x, num("1.5"))))
    f = Dict{String,Any}("name" => name("f"), "params" => Any[name("t")],
        "body" => bin("Pow", var("t"), num("3")), "keywords" => Any[])
    return [
        request(poly),
        request(poly, keyword("simplify")),
        request(poly, keyword("expand")),
        request(poly, keyword("factor")),
        request(bin("Eq", poly, num("0")), keyword("solve", x)),
        request(trig, keyword("substitute", bin("Eq", x, num("2"))), keyword("float", num("6"))),
        request(call("exp", x), keyword("series", x, num("4"))),
        request(Dict{String,Any}("type" => "Deriv", "var" => Dict{String,Any}("name" => name("x")), "order" => nothing, "body" => trig)),
        request(Dict{String,Any}("type" => "Integral", "var" => Dict{String,Any}("name" => name("x")), "bounds" => nothing, "body" => poly)),
        request(Dict{String,Any}("type" => "Matrix", "rows" => 2, "cols" => 2, "cells" => Any[x, num("1"), num("2"), x])),
        request(call("f", x); definitions=Any[f]),
    ]
end

_install_builtins!()

end # module SymbolicBridge
