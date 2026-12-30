"""在标准输出生成模拟域的确定性输入；不读取、复制游戏源码。"""
import json


def frame_events(frame):
    events = []
    if frame == 0:
        events.append({'Key': ['KeyW', True]})
    if frame == 299:
        events.append({'Key': ['KeyW', False]})
    events.append({'PointerDelta': [0.0125, 0.025 if frame < 30 else 0]})
    for button, phase in ((0, 6), (2, 18)):
        if frame % 24 in (phase, phase + 1):
            events.append({'MouseButton': [button, frame % 24 == phase]})
    events.append({'Tick': [1 / 60]})
    return [{'type': 'InputEvent', 'data': event} for event in events]


if __name__ == '__main__':
    print(json.dumps(dict(call='voxel.world.setup', frames=300, budget=200000000, fuel=5000000,
                          depth=1024, inputs=[frame_events(frame) for frame in range(300)])))
