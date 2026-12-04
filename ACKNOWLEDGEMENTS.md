# Acknowledgements

- The feature scope of ShopKit was inspired by [Kyon147/laravel-shopify](https://github.com/Kyon147/laravel-shopify) (MIT), maintained by Luke Walsh (Kyon147) and JonPurvis and originally created by Tyler King (gnikyt). ShopKit is an independent implementation written from Shopify's public documentation. It contains no code from that project. If you build Shopify apps with Laravel PHP, use laravel-shopify.
- Some conveniences (custom-app mode with a fixed token, lenient store-domain parsing, REST resource helpers) were inspired by the feature list in the README of [jeffersongoncalves/laravel-rust-shopify](https://github.com/jeffersongoncalves/laravel-rust-shopify) (MIT). ShopKit contains no code from that project.
- The security test matrix (`spec/SPEC.md`, section 10) turns the publicly described issues in advisory GHSA-vj26-42vf-4x4v into tests, so the same class of bug cannot appear here. Thanks to the people who found and disclosed them.
- [Laravel Rust](https://github.com/laravel/rust) by Taylor Otwell and the Laravel team.
