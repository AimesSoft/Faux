import SwiftUI

@main
struct Launcher: App {
    @StateObject private var app = Driver()
    @Environment(\.scenePhase) private var phase
    var body:some Scene {
        WindowGroup {
            ZStack(alignment:.topLeading) {
                CanvasView(app:app)
                #if os(iOS)
                if !app.benchmark { PadOverlay(input:app.input) }
                #endif
                if !app.benchmark {
                    HStack {
                        Button {app.pause();app.menu = true} label:{
                            Image(systemName:"slider.horizontal.3").frame(width:44,height:44)
                        }.buttonStyle(.plain)
                    }.foregroundColor(.white).background(.black.opacity(0.52),in:Capsule()).padding(10)
                    if app.hud {
                        Text(app.status).font(.system(.caption,design:.monospaced))
                            .foregroundColor(.white).padding(8)
                            .background(.black.opacity(0.6),in:Capsule())
                            .frame(maxWidth:.infinity).padding(.top,16).allowsHitTesting(false)
                    }
                }
                if !app.error.isEmpty {
                    Text(app.error).foregroundStyle(.white).padding().background(.black).padding(64)
                }
            }
            .background(Color.black.ignoresSafeArea())
            #if os(iOS)
            .statusBarHidden()
            .persistentSystemOverlays(.hidden)
            #else
            .frame(minWidth:640,idealWidth:1024,minHeight:360,idealHeight:600)
            #endif
            .onChange(of:phase) { value in
                app.active = value == .active
                if !app.active {app.pause()}
            }
            .sheet(isPresented:$app.menu) {
                VStack {
                    HStack {
                        Button("返回"){app.menu = false}
                        Spacer()
                        Toggle("帧耗时",isOn:$app.hud).fixedSize()
                        Spacer()
                        Button("应用并重开"){app.restart()}.buttonStyle(.borderedProminent)
                    }
                    ScrollView {
                        ForEach(app.mods,id:\.self){ name in
                            Toggle(name,isOn:Binding(get:{app.enabled.contains(name)},set:{value in
                                if value {app.enabled.insert(name)} else {app.enabled.remove(name)}
                            })).padding(.vertical,5).frame(maxWidth:.infinity,alignment:.leading)
                        }
                    }
                }.padding(20).frame(minWidth:320,minHeight:230)
            }
        }
    }
}
