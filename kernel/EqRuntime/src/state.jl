# The state of a worksheet as bytes: the values its names are bound to, written so that reading
# them back gives a value of exactly the same Julia type with exactly the same bits. A results
# file keeps them, and opening the worksheet binds them again instead of calculating.
#
# A table is a little-endian `UInt64` count, then each value as a `UInt64` byte length and its
# bytes. A value is a tag byte and its payload:
#
#   0x00 nothing
#   0x01 Float64      8 bytes
#   0x02 ComplexF64   16 bytes (real, imaginary)
#   0x03 Int64        8 bytes
#   0x04 String       UInt64 length, UTF-8 bytes
#   0x05 quantity     the magnitude (a value of tag 1, 2 or 3), the dimension (below)
#   0x06 range        start, step and stop (values), Int64 count, UInt8 snapped
#   0x07 array        element type (below), UInt8 rank, UInt64 per dimension, then the elements:
#                     one block of bytes for Float64, ComplexF64 and Int64 elements, column-major,
#                     one value each otherwise
#
# A dimension is a UInt8 count of base dimensions, each a UInt8 base (1 length, 2 mass, 3 time,
# 4 current, 5 temperature, 6 amount, 7 luminosity) and its exponent as Int64 numerator and
# denominator. An element type is a tag byte: 0x00 Nothing, 0x01 Float64, 0x02 ComplexF64, 0x03
# Int64, 0x04 String, 0x08 Any, 0x05 a quantity type (magnitude type, dimension), 0x06 a range
# type (start type, step type), 0x07 an array type (element type, UInt8 rank).
#
# Reading builds only these types and runs no code.

"A value that has no state bytes: its region is calculated again instead of restored."
struct Unstorable <: Exception
    what::String
end

const _STATE_BASES = ("length", "mass", "time", "current", "temperature", "amount", "luminosity")
const _STATE_MAX_RANK = 8

_put!(io::IO, value::UInt8) = write(io, value)
_put!(io::IO, value::Union{Float64,Int64,UInt64}) = write(io, htol(value))

function _put_dimension!(io::IO, dims)
    components = Tuple{Int,Int64,Int64}[]
    for component in typeof(dims).parameters[1]
        name = get(_DIMENSION_NAMES, typeof(component).parameters[1], nothing)
        name === nothing && throw(Unstorable("dimension"))
        power = Rational{Int64}(component.power)
        push!(components, (_DIMENSION_ORDER[name], numerator(power), denominator(power)))
    end
    sort!(components)
    _put!(io, UInt8(length(components)))
    for (base, numerator, denominator) in components
        _put!(io, UInt8(base))
        _put!(io, numerator)
        _put!(io, denominator)
    end
end

# The SI units of a dimension written by `_put_dimension!`.
function _units_of(dims)
    units = Unitful.NoUnits
    for component in typeof(dims).parameters[1]
        name = _DIMENSION_NAMES[typeof(component).parameters[1]]
        units *= _BASE_UNITS[name]^component.power
    end
    units
end

# A quantity is stored when its type is the one reading gives back: SI base units.
function _check_quantity_type(type::Type)
    magnitude = type.parameters[1]
    magnitude in (Float64, ComplexF64, Int64) || throw(Unstorable("quantity magnitude"))
    typeof(zero(magnitude) * _units_of(type.parameters[2])) === type ||
        throw(Unstorable("quantity unit"))
end

function _put_type!(io::IO, type::Type)
    if type === Nothing
        _put!(io, 0x00)
    elseif type === Float64
        _put!(io, 0x01)
    elseif type === ComplexF64
        _put!(io, 0x02)
    elseif type === Int64
        _put!(io, 0x03)
    elseif type === String
        _put!(io, 0x04)
    elseif type === Any
        _put!(io, 0x08)
    elseif type isa DataType && type <: Unitful.Quantity
        _check_quantity_type(type)
        _put!(io, 0x05)
        _put_type!(io, type.parameters[1])
        _put_dimension!(io, type.parameters[2])
    elseif type isa DataType && type <: EqRange
        _put!(io, 0x06)
        _put_type!(io, type.parameters[1])
        _put_type!(io, type.parameters[2])
    elseif type isa DataType && type <: Array
        rank = type.parameters[2]
        rank isa Int && 1 <= rank <= _STATE_MAX_RANK || throw(Unstorable("array rank"))
        _put!(io, 0x07)
        _put_type!(io, type.parameters[1])
        _put!(io, UInt8(rank))
    else
        throw(Unstorable(string(type)))
    end
end

function _put_value!(io::IO, value)
    if value === nothing
        _put!(io, 0x00)
    elseif value isa Float64
        _put!(io, 0x01)
        _put!(io, value)
    elseif value isa ComplexF64
        _put!(io, 0x02)
        _put!(io, real(value))
        _put!(io, imag(value))
    elseif value isa Int64
        _put!(io, 0x03)
        _put!(io, value)
    elseif value isa String
        _put!(io, 0x04)
        _put!(io, UInt64(sizeof(value)))
        write(io, value)
    elseif value isa Unitful.Quantity
        _check_quantity_type(typeof(value))
        _put!(io, 0x05)
        _put_value!(io, value.val)
        _put_dimension!(io, dimension(value))
    elseif value isa EqRange
        _put!(io, 0x06)
        _put_value!(io, value.start)
        _put_value!(io, value.step)
        _put_value!(io, value.stop)
        _put!(io, Int64(value.count))
        _put!(io, UInt8(value.snapped))
    elseif value isa Array
        element = eltype(value)
        ndims(value) <= _STATE_MAX_RANK || throw(Unstorable("array rank"))
        _put!(io, 0x07)
        _put_type!(io, element)
        _put!(io, UInt8(ndims(value)))
        for extent in size(value)
            _put!(io, UInt64(extent))
        end
        if element in (Float64, ComplexF64, Int64)
            for x in value
                if element === ComplexF64
                    _put!(io, real(x))
                    _put!(io, imag(x))
                else
                    _put!(io, x)
                end
            end
        else
            for x in value
                _put_value!(io, x)
            end
        end
    else
        throw(Unstorable(string(typeof(value))))
    end
end

"""
    state_bytes(value)

The bytes of `value` in the state format, or `nothing` when its type has none (a function, an
opaque handle, any object outside the format).
"""
function state_bytes(value)
    io = IOBuffer()
    try
        _put_value!(io, value)
    catch error
        error isa Unstorable && return nothing
        rethrow()
    end
    take!(io)
end

"A table of values already written by [`state_bytes`](@ref)."
function state_table(values::AbstractVector{Vector{UInt8}})
    io = IOBuffer()
    _put!(io, UInt64(length(values)))
    for bytes in values
        _put!(io, UInt64(length(bytes)))
        write(io, bytes)
    end
    take!(io)
end

struct _Reader
    bytes::Vector{UInt8}
    position::Base.RefValue{Int}
end

function _take(reader::_Reader, count::Integer)
    start = reader.position[]
    count >= 0 && start + count - 1 <= length(reader.bytes) ||
        throw(ArgumentError("truncated state"))
    reader.position[] = start + count
    view(reader.bytes, start:start+count-1)
end

_get(reader::_Reader, ::Type{UInt8}) = only(_take(reader, 1))
_get(reader::_Reader, ::Type{T}) where {T<:Union{Float64,Int64,UInt64}} =
    ltoh(reinterpret(T, _take(reader, 8))[1])

function _get_dimension(reader::_Reader)
    units = Unitful.NoUnits
    count = _get(reader, UInt8)
    count <= length(_STATE_BASES) || throw(ArgumentError("invalid dimension"))
    for _ in 1:count
        base = Int(_get(reader, UInt8))
        1 <= base <= length(_STATE_BASES) || throw(ArgumentError("invalid dimension"))
        numerator = _get(reader, Int64)
        denominator = _get(reader, Int64)
        denominator > 0 || throw(ArgumentError("invalid dimension"))
        units *= _BASE_UNITS[_STATE_BASES[base]]^(numerator // denominator)
    end
    units
end

function _get_type(reader::_Reader, depth::Int=0)
    depth > 32 && throw(ArgumentError("state nested too deeply"))
    tag = _get(reader, UInt8)
    tag == 0x00 && return Nothing
    tag == 0x01 && return Float64
    tag == 0x02 && return ComplexF64
    tag == 0x03 && return Int64
    tag == 0x04 && return String
    tag == 0x08 && return Any
    if tag == 0x05
        magnitude = _get_type(reader, depth + 1)
        magnitude in (Float64, ComplexF64, Int64) || throw(ArgumentError("invalid quantity type"))
        return typeof(zero(magnitude) * _get_dimension(reader))
    elseif tag == 0x06
        start = _get_type(reader, depth + 1)
        step = _get_type(reader, depth + 1)
        return EqRange{start,step}
    elseif tag == 0x07
        element = _get_type(reader, depth + 1)
        rank = Int(_get(reader, UInt8))
        1 <= rank <= _STATE_MAX_RANK || throw(ArgumentError("invalid array rank"))
        return Array{element,rank}
    end
    throw(ArgumentError("unknown state type $tag"))
end

function _get_value(reader::_Reader, depth::Int=0)
    depth > 32 && throw(ArgumentError("state nested too deeply"))
    tag = _get(reader, UInt8)
    if tag == 0x00
        return nothing
    elseif tag == 0x01
        return _get(reader, Float64)
    elseif tag == 0x02
        re = _get(reader, Float64)
        return complex(re, _get(reader, Float64))
    elseif tag == 0x03
        return _get(reader, Int64)
    elseif tag == 0x04
        nbytes = _get(reader, UInt64)
        return String(copy(_take(reader, nbytes)))
    elseif tag == 0x05
        magnitude = _get_value(reader, depth + 1)
        magnitude isa Union{Float64,ComplexF64,Int64} || throw(ArgumentError("invalid quantity"))
        return magnitude * _get_dimension(reader)
    elseif tag == 0x06
        start = _get_value(reader, depth + 1)
        step = _get_value(reader, depth + 1)
        stop = _get_value(reader, depth + 1)
        typeof(start) === typeof(stop) || throw(ArgumentError("invalid range"))
        count = _get(reader, Int64)
        snapped = _get(reader, UInt8)
        snapped <= 0x01 || throw(ArgumentError("invalid range"))
        return EqRange{typeof(start),typeof(step)}(start, step, stop, Int(count), snapped == 0x01)
    elseif tag == 0x07
        element = _get_type(reader, depth + 1)
        rank = Int(_get(reader, UInt8))
        1 <= rank <= _STATE_MAX_RANK || throw(ArgumentError("invalid array rank"))
        dims = ntuple(_ -> Int(_get(reader, UInt64)), rank)
        count = prod(dims; init=1)
        # Every element takes at least one byte: a count beyond the bytes left is corrupt.
        count <= length(reader.bytes) - reader.position[] + 1 || throw(ArgumentError("truncated state"))
        array = Array{element,rank}(undef, dims)
        if element === Float64 || element === Int64
            for index in 1:count
                array[index] = _get(reader, element)
            end
        elseif element === ComplexF64
            for index in 1:count
                re = _get(reader, Float64)
                array[index] = complex(re, _get(reader, Float64))
            end
        else
            for index in 1:count
                x = _get_value(reader, depth + 1)
                x isa element || throw(ArgumentError("state element of the wrong type"))
                array[index] = x
            end
        end
        return array
    end
    throw(ArgumentError("unknown state value $tag"))
end

"The value of bytes written by [`state_bytes`](@ref)."
function state_value(bytes::AbstractVector{UInt8})
    reader = _Reader(Vector{UInt8}(bytes), Ref(1))
    value = _get_value(reader)
    reader.position[] == length(reader.bytes) + 1 || throw(ArgumentError("trailing state bytes"))
    value
end

"The values of a table written by [`state_table`](@ref)."
function state_values(bytes::AbstractVector{UInt8})
    reader = _Reader(Vector{UInt8}(bytes), Ref(1))
    count = _get(reader, UInt64)
    count <= length(reader.bytes) ÷ 8 || throw(ArgumentError("truncated state"))
    values = Vector{Any}(undef, count)
    for index in 1:count
        nbytes = _get(reader, UInt64)
        values[index] = state_value(_take(reader, nbytes))
    end
    reader.position[] == length(reader.bytes) + 1 || throw(ArgumentError("trailing state bytes"))
    values
end
