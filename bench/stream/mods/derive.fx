module derive : sim
use stream.data.*
generate aliases in import_data after optional source.import_data {
    for (_, codec) in Encodings {
        if codec.value == 27 {
            define Encodings["derived"] = Encoding { name: codec.name + "-alias", value: codec.value }
        }
    }
}
