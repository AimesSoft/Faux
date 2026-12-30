module source : sim
use stream.data.*
generate extra in import_data {
    define Encodings["packed"] = Encoding { name: "packed", value: 27 }
}
