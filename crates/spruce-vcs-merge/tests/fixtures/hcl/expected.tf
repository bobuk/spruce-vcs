variable "region" {
  default = "eu"
}

resource "shop_cart" "main" {
  size = 2
  name = "cart"
}

variable "one" {}

variable "two" {}

# the last one
output "keep" {
  value = 9
}
