module t : sim
phase p
resource out { omitted: Text, explicit: Text }
system s in p {
    world.out.omitted = format(1.5)
    world.out.explicit = format(1.5, 1)
}
