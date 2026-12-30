class User < ApplicationRecord
  attr_accessor :name, :age
  def self.find_by_name!(name) = where(name: name).first
  def full?; "#{@first} #{last.upcase}"; end # c
  VALUES = %w[a b].freeze; x = a ? b : c; puts 'it' unless nil
end
