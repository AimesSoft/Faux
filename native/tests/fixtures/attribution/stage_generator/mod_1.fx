module doubler : sim
use base.*
generate doubled in content {
    for (id, item) in Stock { define Stock[id.name + "_double"] = Item { n: item.n * 2 } }
}
