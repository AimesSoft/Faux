#if os(macOS) || targetEnvironment(simulator)
import Foundation

func verify() throws {
    let engine = Engine()
    func send(_ message: String) throws -> [String: Any] {
        let reply = try engine.request(message)
        let state = try JSONSerialization.jsonObject(with: Data(reply.utf8)) as! [String: Any]
        precondition(state["errors"] == nil, "编译或请求失败：\(state["errors"]!)")
        return state
    }
    func packed(_ state: [String: Any]) -> Int? {
        let registries = state["registries"] as! [String: Any]
        let encodings = registries["Encodings"] as! [String: Any]
        return (encodings["packed"] as? [String: Any])?["value"] as? Int
    }
    let base = try send(#"{"op":"load","enabled":[]}"#)
    precondition(packed(base) == nil)
    let advanced = try send(#"{"op":"step","frames":3}"#)
    precondition(advanced["frame"] as? Int == 3)
    let modded = try send(#"{"op":"load","enabled":["source","normalize"]}"#)
    precondition(modded["frame"] as? Int == 0 && packed(modded) == 27)
    let saved = try send(#"{"op":"step","inputs":[{"type":"Command","value":{"Save":["第一格"]}}]}"#)
    let log = saved["log"] as! [String]
    precondition(log.contains { $0.contains("已存档到「第一格」") })
    print("存档输入：\(log.joined(separator: "；"))")
    _ = try send(#"{"op":"load","enabled":["boost","ratio"]}"#)
    let state = try send(#"{"op":"step","frames":1000}"#)
    let inputs = (state["entities"] as! [[String: Any]]).map {
        ["type": "Command", "value": ["Remove": [$0["id"]!]]] as [String: Any]
    }
    let command = try JSONSerialization.data(withJSONObject: ["op": "step", "inputs": inputs])
    let stopped = try send(String(decoding: command, as: UTF8.self))
    precondition(stopped["frame"] as? Int == 1000)
    let fault = stopped["fault"] as! [String: Any]
    precondition(fault["module"] as? String == "ratio")
    let retry = try send(#"{"op":"retry"}"#)
    precondition((retry["fault"] as! NSDictionary).isEqual(to: fault) && retry["frame"] as? Int == stopped["frame"] as? Int)
    print("故障：停在第 \(stopped["frame"]!) 帧，\(fault)，重试未越过故障帧")
    let checked = try send(#"{"op":"verify"}"#)
    print("FAUX_VERIFY_OK \(checked)")
}
#endif
