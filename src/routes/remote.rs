use laravel::prelude::*;

/// Routes Wings calls on the panel, under `/api/remote`.
pub fn routes(route: &mut Router) {
    route.prefix("/remote").group(|_route| {});
}
