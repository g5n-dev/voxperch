import EventKit
import Foundation

// Codes shared with src/calendar.rs. Status checks never request permission.
private enum CalendarResult: Int32 {
    case authorized = 0, undecided = 1, denied = 2, restricted = 3
    case unavailable = 4, missingCalendar = 5, invalidEvent = 6, saveFailed = 7, requesting = 8

    static var current: Self {
        switch EKEventStore.authorizationStatus(for: .event) {
        case .writeOnly, .fullAccess: return .authorized
        case .notDetermined: return .undecided
        case .denied: return .denied
        case .restricted: return .restricted
        @unknown default: return .unavailable
        }
    }
}

@_cdecl("ls_calendar_status")
public func lsCalendarStatus() -> Int32 {
    CalendarResult.current.rawValue
}

public typealias CalendarCallback = @convention(c) (UnsafeMutableRawPointer?, Int32) -> Void

// Swift only forwards this opaque context, exactly once, to the Rust callback.
private struct CalendarReply: @unchecked Sendable {
    let context: UnsafeMutableRawPointer?
    let callback: CalendarCallback
    @MainActor static var requesting = false
}

// The only entry point allowed to trigger the system dialog.
@_cdecl("ls_calendar_authorize")
public func lsCalendarAuthorize(_ context: UnsafeMutableRawPointer?, _ callback: CalendarCallback) {
    let reply = CalendarReply(context: context, callback: callback)
    Task { @MainActor in
        let status = CalendarResult.current
        guard status == .undecided else {
            reply.callback(reply.context, status.rawValue)
            return
        }
        guard !CalendarReply.requesting else {
            reply.callback(reply.context, CalendarResult.requesting.rawValue)
            return
        }
        CalendarReply.requesting = true
        defer { CalendarReply.requesting = false }
        do {
            let granted = try await EKEventStore().requestWriteOnlyAccessToEvents()
            reply.callback(reply.context, (granted ? CalendarResult.authorized : .denied).rawValue)
        } catch {
            reply.callback(reply.context, CalendarResult.unavailable.rawValue)
        }
    }
}

// A new store is confined to the calling worker thread. No event queries, participants,
// alarms or invitations. Only the destination for a new event is obtained from EventKit.
@_cdecl("ls_calendar_create")
public func lsCalendarCreate(
    _ title: UnsafePointer<CChar>?, _ startMs: Int64, _ endMs: Int64, _ note: UnsafePointer<CChar>?
) -> Int32 {
    autoreleasepool {
        let status = CalendarResult.current
        guard status == .authorized else { return status.rawValue }
        guard let title, let text = String(validatingUTF8: title), !text.isEmpty,
              let note, let details = String(validatingUTF8: note), endMs > startMs else {
            return CalendarResult.invalidEvent.rawValue
        }
        let store = EKEventStore()
        guard let destination = store.defaultCalendarForNewEvents else {
            return CalendarResult.missingCalendar.rawValue
        }
        let event = EKEvent(eventStore: store)
        event.calendar = destination
        event.title = text
        event.startDate = Date(timeIntervalSince1970: Double(startMs) / 1000)
        event.endDate = Date(timeIntervalSince1970: Double(endMs) / 1000)
        if !details.isEmpty { event.notes = details }
        do {
            try store.save(event, span: .thisEvent, commit: true)
            return CalendarResult.authorized.rawValue
        } catch {
            return CalendarResult.saveFailed.rawValue
        }
    }
}
