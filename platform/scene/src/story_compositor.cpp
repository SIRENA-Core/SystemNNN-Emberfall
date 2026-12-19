#include "emberfall/story_compositor.hpp"
#include <algorithm>
#include <cstring>
#include <stdexcept>
#include <utility>

namespace emberfall::scene {

std::string format_plane_key(const PlaneKey& key) {
    return std::to_string(key[0])+","+std::to_string(key[1])+","+std::to_string(key[2])+","+
           std::to_string(key[3])+","+std::to_string(key[4])+","+std::to_string(key[5]);
}

void PlaneMailbox::set_attached(bool attached) {
    std::lock_guard<std::mutex> lock(mutex_);
    attached_=attached;
    if (!attached) {
        front_.reset();
        spare_.reset();
        key_={};
        has_plane_=false;
    }
}

bool PlaneMailbox::attached() const {
    std::lock_guard<std::mutex> lock(mutex_);
    return attached_;
}

void PlaneMailbox::push(const render::Byte* rgba,std::size_t stride,unsigned width,unsigned height,
                        const PlaneKey& key,bool show_backdrop,const render::Byte* floating,std::size_t floating_stride) {
    if (rgba) {
        if (width==0 || height==0 || width>render::max_dimension || height>render::max_dimension ||
            static_cast<std::uint64_t>(width)*height>render::max_pixels || stride<std::size_t{width}*4)
            throw std::invalid_argument("Invalid message plane buffer");
    }
    if (floating && (!rgba || floating_stride<std::size_t{width}*4))
        throw std::invalid_argument("Invalid floating plane buffer");
    std::shared_ptr<render::MessagePlane> buffer;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (!attached_) return;
        buffer=std::move(spare_);
    }
    if (!buffer) buffer=std::make_shared<render::MessagePlane>();
    buffer->show_backdrop=show_backdrop;
    if (rgba) {
        const std::size_t row_bytes=std::size_t{width}*4;
        const std::size_t total_bytes=row_bytes*height;
        buffer->width=width;
        buffer->height=height;
        buffer->stride=row_bytes;
        buffer->rgba.resize(total_bytes);
        if (stride==row_bytes) {
            std::memcpy(buffer->rgba.data(),rgba,total_bytes);
        } else {
            for (unsigned y=0;y<height;++y)
                std::memcpy(buffer->rgba.data()+std::size_t{y}*row_bytes,rgba+std::size_t{y}*stride,row_bytes);
        }
    } else {
        buffer->width=0;
        buffer->height=0;
        buffer->stride=0;
        buffer->rgba.clear();
    }
    if (floating) {
        const std::size_t row_bytes=std::size_t{width}*4;
        const std::size_t total_bytes=row_bytes*height;
        if (floating_stride==row_bytes) {
            buffer->floating_rgba.assign(floating,floating+total_bytes);
        } else {
            buffer->floating_rgba.resize(total_bytes);
            for (unsigned y=0;y<height;++y)
                std::memcpy(buffer->floating_rgba.data()+std::size_t{y}*row_bytes,
                            floating+std::size_t{y}*floating_stride,row_bytes);
        }
    } else buffer->floating_rgba.clear();
    std::shared_ptr<render::MessagePlane> discarded;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (!attached_) {
            discarded=std::move(buffer);
            return;
        }
        if (front_ && front_.use_count()==1) spare_=std::move(front_);
        else discarded=std::move(front_);
        front_=std::move(buffer);
        key_=key;
        has_plane_=true;
        ++revision_;
    }
}

PlaneMailbox::Snapshot PlaneMailbox::snapshot() const {
    std::lock_guard<std::mutex> lock(mutex_);
    return Snapshot{front_,key_,revision_,has_plane_,attached_};
}

StoryCompositor::StoryCompositor(std::shared_ptr<PlaneMailbox> mailbox,WarningLogger logger)
    : mailbox_(mailbox ? std::move(mailbox) : std::make_shared<PlaneMailbox>()),
      logger_(std::move(logger)) {}

void StoryCompositor::reset_present_state() noexcept {
    presented_key_={};
    last_expected_key_={};
    presented_revision_=0;
    skip_ticks_=0;
    has_presented_=false;
    presented_with_plane_=false;
    has_expected_key_=false;
    fallback_logged_=false;
    pending_retry_=false;
}

bool StoryCompositor::waiting_for_draw(const GameSession& game) const {
    if (game.state().wait!=Wait::Draw || !game.needs_message_plane() || !mailbox_->attached()) return false;
    // A capped renderer may not have tried the first DRAW yet. Its timer
    // cannot consume a frame using the preceding PRINT's acknowledgement.
    return pending_retry_ || !presented_with_plane_ ||
           !scene_plane_key_matches(presented_key_,game.expected_plane_key());
}

StoryCompositor::PresentOutcome StoryCompositor::present(GameSession& game,bool force_repaint,bool story_mode,
                                                         const SubmitCallback& submit,
                                                         const render::Surface* override_surface,
                                                         const GpuSubmitCallback& gpu_submit) {
    const auto snap=mailbox_->snapshot();
    const bool use_mailbox=story_mode && snap.attached && !override_surface;
    const PlaneKey expected=(story_mode && !override_surface) ? game.expected_plane_key() : PlaneKey{};
    const bool needs_plane=use_mailbox && game.needs_message_plane();
    const bool revision_changed=needs_plane && snap.has_plane && snap.revision!=presented_revision_;
    const bool plane_state_changed=
        needs_plane!=presented_with_plane_ ||
        (needs_plane && !scene_plane_key_matches(expected,presented_key_));

    if (!force_repaint && has_presented_ && !game.needs_redraw() && !revision_changed &&
        !plane_state_changed && !pending_retry_) {
        if (story_mode && !override_surface && !needs_plane) presented_key_=expected;
        return PresentOutcome::Idle;
    }

    if (needs_plane) {
        const bool matching=snap.has_plane && scene_plane_key_matches(snap.key,expected);
        if (!matching) {
            if (!has_expected_key_ || !scene_plane_key_matches(expected,last_expected_key_)) {
                has_expected_key_=true;
                last_expected_key_=expected;
                skip_ticks_=0;
                fallback_logged_=false;
            }
            if (skip_ticks_<max_skip_ticks) {
                ++skip_ticks_;
                pending_retry_=true;
                return PresentOutcome::SkippedPending;
            }
            if (!fallback_logged_) {
                fallback_logged_=true;
                if (logger_) {
                    logger_("StoryCompositor fallback: UI plane key ["+format_plane_key(expected)+
                            "] not ready after "+std::to_string(max_skip_ticks)+
                            " skipped ticks; retaining the last complete frame");
                }
            }
            // Audio and the event loop keep running. Never publish a new scene
            // without its UI, nor acknowledge an image that was not displayed.
            pending_retry_=true;
            return PresentOutcome::SkippedPending;
        }
        has_expected_key_=true;
        last_expected_key_=expected;
        skip_ticks_=0;
        fallback_logged_=false;
        game.set_message_plane(snap.plane);
        if (gpu_submit) {
            auto gpu=game.prepare_gpu_story_frame();
            if (gpu.eligible && gpu_submit(gpu)) {
                game.after_present_gpu();
                has_presented_=true;
                presented_with_plane_=true;
                pending_retry_=false;
                presented_key_=snap.key;
                presented_revision_=snap.revision;
                return PresentOutcome::Presented;
            }
        }
        const auto& frame=game.surface();
        // Pass D is display-only. Pass C remains the authoritative clean frame
        // inside GameSession, including when ANativeWindow submission fails.
        const auto* visible=&frame;
        if (snap.plane && !snap.plane->floating_rgba.empty()) {
            display_=frame;
            const auto& floating=snap.plane->floating_rgba;
            if (floating.size()!=std::size_t{frame.width}*frame.height*4)
                throw std::invalid_argument("Invalid floating plane dimensions");
            for (std::size_t px=0,rgb=0;px<floating.size();px+=4,rgb+=3) {
                if (floating[px+3]==0) continue;
                const unsigned inverse=255U-floating[px+3];
                for (std::size_t c=0;c<3;++c)
                    display_.rgb[rgb+c]=static_cast<render::Byte>(std::min(255U,
                        unsigned(floating[px+c])+(unsigned(display_.rgb[rgb+c])*inverse+127U)/255U));
            }
            visible=&display_;
        }
        if (!submit(*visible)) {
            pending_retry_=true;
            return PresentOutcome::SubmitFailed;
        }
        game.after_present();
        has_presented_=true;
        presented_with_plane_=true;
        pending_retry_=false;
        presented_key_=snap.key;
        presented_revision_=snap.revision;
        return PresentOutcome::Presented;
    }

    game.clear_message_plane();
    skip_ticks_=0;
    fallback_logged_=false;
    has_expected_key_=false;
    // A plain DRAW or an overlap still has a GPU scene, even without a
    // dialogue plane. Do not acknowledge it before the swapchain accepts it.
    if (use_mailbox && gpu_submit && (game.state().wait==Wait::Draw || game.state().wait==Wait::Overlap)) {
        const auto gpu=game.prepare_gpu_story_frame();
        if (gpu.eligible && gpu_submit(gpu)) {
            game.after_present_gpu();
            has_presented_=true;
            presented_with_plane_=false;
            pending_retry_=false;
            presented_key_=expected;
            presented_revision_=snap.revision;
            return PresentOutcome::Presented;
        }
    }
    const auto& frame=override_surface ? *override_surface : game.surface();
    if (!submit(frame)) {
        pending_retry_=true;
        return PresentOutcome::SubmitFailed;
    }
    if (!override_surface) game.after_present();
    has_presented_=true;
    presented_with_plane_=false;
    pending_retry_=false;
    presented_key_=(story_mode && !override_surface) ? expected : PlaneKey{};
    if (use_mailbox) presented_revision_=snap.revision;
    return PresentOutcome::Presented;
}

} // namespace emberfall::scene
