#pragma once

namespace molo {

// Reserved extension seams for Milestones 2-5 static C++20 modules inside MoLo.Core.dll.
// In v0.1 these return nullptr from CoreContext until implemented by their milestone modules.

class IRenderBridge {
public:
    virtual ~IRenderBridge() = default;
};

class IAudioDialogueBridge {
public:
    virtual ~IAudioDialogueBridge() = default;
};

class IAnimFaceBridge {
public:
    virtual ~IAnimFaceBridge() = default;
};

class IVehicleBridge {
public:
    virtual ~IVehicleBridge() = default;
};

class ISaveGraphBridge {
public:
    virtual ~ISaveGraphBridge() = default;
};

}  // namespace molo
