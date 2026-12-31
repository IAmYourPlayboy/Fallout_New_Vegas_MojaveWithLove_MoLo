#pragma once

namespace molo {

class CoreRuntime {
public:
    static CoreRuntime& Instance();

    // Called from background worker thread spawned in DllMain or NVSEPlugin_Load.
    void StartOnce();
    void RequestShutdown();

private:
    CoreRuntime() = default;
    void Run();
};

}  // namespace molo
