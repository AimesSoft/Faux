import SwiftUI
import WebKit

final class Bridge: NSObject, WKUIDelegate, WKNavigationDelegate {
    let web = Bundle.main.resourceURL!.appendingPathComponent("Web")
    let engine = Engine(sources: Bundle.main.resourceURL!.appendingPathComponent("FauxSources"))

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        decisionHandler(action.request.url?.standardizedFileURL == web.appendingPathComponent("index.html").standardizedFileURL ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String,
                 defaultText: String?, initiatedByFrame frame: WKFrameInfo,
                 completionHandler: @escaping (String?) -> Void) {
        guard frame.isMainFrame, prompt == "faux", let message = defaultText else { completionHandler(nil); return }
        do { completionHandler(try engine.request(message)) }
        catch {
            let errors = ["errors": ["无法读取游戏请求或源码：\(error.localizedDescription)"]]
            completionHandler(String(decoding: try! JSONEncoder().encode(errors), as: UTF8.self))
        }
    }

    func makeView() -> WKWebView {
        let view = WKWebView()
        view.uiDelegate = self
        view.navigationDelegate = self
        view.loadFileURL(web.appendingPathComponent("index.html"), allowingReadAccessTo: web)
        return view
    }
}

#if os(macOS)
struct GameView: NSViewRepresentable {
    func makeCoordinator() -> Bridge { Bridge() }
    func makeNSView(context: Context) -> WKWebView { context.coordinator.makeView() }
    func updateNSView(_ view: WKWebView, context: Context) {}
}
#else
struct GameView: UIViewRepresentable {
    func makeCoordinator() -> Bridge { Bridge() }
    func makeUIView(context: Context) -> WKWebView { context.coordinator.makeView() }
    func updateUIView(_ view: WKWebView, context: Context) {}
}
#endif
